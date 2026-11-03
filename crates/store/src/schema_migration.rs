use super::{
    CURRENT_SCHEMA_VERSION, StoreError, context_compaction, handoff_context, lifecycle,
    manual_context_compaction, migration, project_definition, project_lead, project_mutation,
    routine, run_attempt_pointer, run_handoff_fence, seat_model, seat_turn, team_composition, todo,
    user_model,
};
use rusqlite::{Connection, TransactionBehavior};

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == CURRENT_SCHEMA_VERSION {
        return Ok(());
    }
    if version == CURRENT_SCHEMA_VERSION - 1 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "ALTER TABLE missions ADD COLUMN goal TEXT;
             ALTER TABLE missions ADD COLUMN done_condition TEXT;",
        )?;
        transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
        transaction.commit()?;
        return Ok(());
    }
    if version != 0 {
        return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(include_str!("current_schema.sql"))?;
    transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    transaction.commit()?;

    user_model::migrate(connection)?;
    migration::migrate_project_list(connection)?;
    migration::migrate_work_execution_inputs(connection)?;
    routine::migrate(connection)?;
    todo::migrate(connection)?;
    seat_turn::migrate(connection)?;
    project_mutation::migrate(connection)?;
    context_compaction::migrate(connection)?;
    team_composition::migrate(connection)?;
    project_lead::migrate(connection)?;
    manual_context_compaction::migrate(connection)?;
    lifecycle::migrate(connection)?;
    project_definition::migrate(connection)?;
    handoff_context::migrate(connection)?;
    run_handoff_fence::migrate(connection)?;
    run_attempt_pointer::migrate(connection)?;
    seat_model::migrate(connection)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema_objects(connection: &Connection) -> Vec<(String, String, String, String)> {
        let mut statement = connection
            .prepare(
                "SELECT type,name,tbl_name,sql FROM sqlite_master
                 WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'
                 ORDER BY type,name",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    }

    #[test]
    fn fresh_database_starts_at_the_current_schema() {
        let mut connection = Connection::open_in_memory().unwrap();
        let expected = Connection::open_in_memory().unwrap();
        expected
            .execute_batch(include_str!("current_schema.sql"))
            .unwrap();
        expected
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
            .unwrap();
        let expected_objects = schema_objects(&expected);

        migrate(&mut connection).unwrap();
        migrate(&mut connection).unwrap();

        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let table_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let has_current_objects: bool = connection
            .query_row(
                "SELECT COUNT(*)=4 FROM sqlite_master
                 WHERE name IN ('host_conversation_draft','blocked_run_resumes','work_outcomes','routine_occurrences')",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(version, CURRENT_SCHEMA_VERSION);
        assert_eq!(table_count, 54);
        assert!(has_current_objects);
        assert_eq!(schema_objects(&connection), expected_objects);
    }

    #[test]
    fn legacy_schema_version_is_rejected_without_mutation() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION - 2)
            .unwrap();

        assert!(migrate(&mut connection).is_err());

        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION - 2);
    }

    #[test]
    fn schema_54_adds_optional_mission_fields_without_losing_rows() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE missions(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, name TEXT NOT NULL);
                 INSERT INTO missions(id,project_id,name) VALUES('mission-1','project-1','Existing mission');",
            )
            .unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION - 1)
            .unwrap();

        migrate(&mut connection).unwrap();

        let mission: (String, Option<String>, Option<String>) = connection
            .query_row(
                "SELECT name,goal,done_condition FROM missions WHERE id='mission-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(mission, ("Existing mission".into(), None, None));
        assert_eq!(version, CURRENT_SCHEMA_VERSION);
    }
}
