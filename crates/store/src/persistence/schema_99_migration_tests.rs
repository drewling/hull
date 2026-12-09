use super::*;
use hull_core::{ProjectId, SeatId, TaskId};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

const SCHEMA_V99: &str = include_str!("../../tests/fixtures/schema_v99.sql");
const SCHEMA_V100: &str = include_str!("../current_schema.sql");
const HULL_APP_ID: i64 = 0x4855_4c4c;

struct LegacyDb {
    path: PathBuf,
    project: ProjectId,
    task: TaskId,
    run: hull_core::RunId,
    worker: SeatId,
}

fn seed_v99(directory: &Path, version: i64, app_id: i64) -> LegacyDb {
    std::fs::create_dir_all(directory).unwrap();
    let path = directory.join("hull.sqlite");
    let project = ProjectId::new();
    let task = TaskId::new();
    let run = hull_core::RunId::new();
    let worker = SeatId::new();
    let now = hull_core::Timestamp::now().to_string();
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; PRAGMA foreign_keys=ON;",
        )
        .unwrap();
    connection.execute_batch(SCHEMA_V99).unwrap();
    connection
        .pragma_update(None, "application_id", app_id)
        .unwrap();
    connection
        .pragma_update(None, "user_version", version)
        .unwrap();
    connection
        .execute(
            "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,NULL,'Hull','lead',?2)",
            rusqlite::params![SeatId::HULL_LEAD.to_string(), now],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO projects(id,name,created_at,root) VALUES(?1,'Migration project',?2,'C:/disposable/project')",
            rusqlite::params![project.to_string(), now],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,?2,'Worker','worker',?3)",
            rusqlite::params![worker.to_string(), project.to_string(), now],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO tasks(id,project_id,title,owner,state,outcome,done_condition) VALUES(?1,?2,'Legacy finished task',?3,'completed','Stored result','Stored completion rule')",
            rusqlite::params![task.to_string(), project.to_string(), worker.to_string()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO runs(id,project_id,task_id,seat_id,state,attempt,route_id,model,started_at,ended_at) VALUES(?1,?2,?3,?4,'completed',1,'fixture-route','fixture-model',?5,?5)",
            rusqlite::params![run.to_string(), project.to_string(), task.to_string(), worker.to_string(), now],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO transcripts(run_id,sequence,attempt,message_id,created_at,message_json) VALUES(?1,0,1,'legacy-message-1',?2,'{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"legacy transcript\"}]}')",
            rusqlite::params![run.to_string(), now],
        )
        .unwrap();
    connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(connection);
    LegacyDb {
        path,
        project,
        task,
        run,
        worker,
    }
}

fn live_rows(connection: &Connection) -> Vec<String> {
    let mut result = Vec::new();
    for sql in [
        "SELECT id,name,created_at,root FROM projects ORDER BY id",
        "SELECT rowid,id,project_id,title,owner,state,outcome,done_condition FROM tasks ORDER BY id",
        "SELECT id,project_id,task_id,seat_id,state,attempt,route_id,model,started_at,ended_at FROM runs ORDER BY id",
        "SELECT run_id,sequence,attempt,message_id,created_at,message_json FROM transcripts ORDER BY run_id,sequence",
    ] {
        let mut statement = connection.prepare(sql).unwrap();
        let count = statement.column_count();
        let rows = statement
            .query_map([], |row| {
                let mut values = Vec::new();
                for index in 0..count {
                    let value: rusqlite::types::Value = row.get(index)?;
                    values.push(format!("{value:?}"));
                }
                Ok(values.join("|"))
            })
            .unwrap();
        result.extend(rows.map(Result::unwrap));
    }
    result
}

fn schema_metadata(connection: &Connection) -> Vec<String> {
    let mut metadata = Vec::new();
    let mut objects = connection
        .prepare("SELECT type,name,tbl_name,COALESCE(sql,'') FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name")
        .unwrap();
    let objects = objects
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .unwrap();
    let objects: Vec<_> = objects.map(Result::unwrap).collect();
    let tables: Vec<_> = objects
        .iter()
        .filter(|(kind, _, _, _)| kind == "table")
        .map(|(_, name, _, _)| name.clone())
        .collect();
    for (kind, name, table, sql) in objects {
        // ALTER TABLE legitimately rewrites this table's stored CREATE SQL. Compare its complete
        // column metadata below and all other schema SQL byte-for-byte.
        if !(kind == "table" && name == "tasks") {
            metadata.push(format!("object:{kind}:{name}:{table}:{sql}"));
        } else {
            let normalized_sql = sql
                .lines()
                .filter(|line| !line.trim_start().starts_with("--"))
                .flat_map(str::split_whitespace)
                .collect::<String>();
            metadata.push(format!("object:table:tasks:{normalized_sql}"));
        }
    }
    for table in tables {
        let quoted = format!("\"{}\"", table.replace('"', "\"\""));
        let mut statement = connection
            .prepare(&format!("PRAGMA table_info({quoted})"))
            .unwrap();
        let columns = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })
            .unwrap();
        for column in columns {
            metadata.push(format!("column:{table}:{:?}", column.unwrap()));
        }
        let mut statement = connection
            .prepare(&format!("PRAGMA foreign_key_list({quoted})"))
            .unwrap();
        let fks = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                ))
            })
            .unwrap();
        for fk in fks {
            metadata.push(format!("fk:{table}:{:?}", fk.unwrap()));
        }
        let mut statement = connection
            .prepare(&format!("PRAGMA index_list({quoted})"))
            .unwrap();
        let indexes = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .unwrap();
        for (name, unique, origin, partial) in indexes.map(Result::unwrap) {
            metadata.push(format!("index:{table}:{name}:{unique}:{origin}:{partial}"));
            let index_quoted = format!("\"{}\"", name.replace('"', "\"\""));
            let mut statement = connection
                .prepare(&format!("PRAGMA index_xinfo({index_quoted})"))
                .unwrap();
            let entries = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })
                .unwrap();
            for entry in entries {
                metadata.push(format!("index-column:{name}:{:?}", entry.unwrap()));
            }
        }
    }
    metadata.sort();
    metadata
}

fn assert_v100_column(connection: &Connection) {
    let mut statement = connection.prepare("PRAGMA table_info(tasks)").unwrap();
    let columns = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .unwrap();
    let columns: Vec<_> = columns.map(Result::unwrap).collect();
    let requester = columns
        .iter()
        .find(|column| column.0 == "requester_seat")
        .unwrap();
    assert_eq!(requester.1, "TEXT");
    assert_eq!(requester.2, 0, "provenance is nullable for historical rows");
    assert_eq!(requester.3, None);
    assert_eq!(requester.4, 0);
}

#[cfg(windows)]
#[test]
fn store_open_migrates_exact_v99_preserving_wal_projects_transcripts_and_schema() {
    let directory = tempfile::tempdir().unwrap();
    let legacy = seed_v99(directory.path(), 99, HULL_APP_ID);
    let connection = Connection::open(&legacy.path).unwrap();
    let backup = legacy.path.with_file_name("hull.sqlite.v98.bak");
    std::fs::copy(&legacy.path, &backup).unwrap();
    let old_backup = Connection::open(&backup).unwrap();
    old_backup.pragma_update(None, "user_version", 98).unwrap();
    old_backup
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(old_backup);
    let backup_bytes = std::fs::read(&backup).unwrap();

    let reader = Connection::open(&legacy.path).unwrap();
    reader.execute_batch("BEGIN;").unwrap();
    let reader_title: String = reader
        .query_row(
            "SELECT title FROM tasks WHERE id=?1",
            [legacy.task.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    connection
        .execute(
            "UPDATE tasks SET title='committed WAL task title' WHERE id=?1",
            [legacy.task.to_string()],
        )
        .unwrap();
    let wal = PathBuf::from(format!("{}-wal", legacy.path.display()));
    assert!(wal.exists() && std::fs::metadata(&wal).unwrap().len() > 32);

    let before_connection = Connection::open(&legacy.path).unwrap();
    let before = live_rows(&before_connection);
    drop(before_connection);
    let store = Store::open(&legacy.path).unwrap();
    assert_eq!(
        store.moved_aside_as(),
        None,
        "a successful in-place migration must not report a reset"
    );
    assert_eq!(
        reader
            .query_row(
                "SELECT title FROM tasks WHERE id=?1",
                [legacy.task.to_string()],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        reader_title,
        "the pre-migration WAL reader retains its snapshot"
    );
    let after = store
        .with_connection(|connection| Ok(live_rows(connection)))
        .unwrap();
    let expected_after: Vec<_> = before
        .iter()
        .map(|row| row.replace("Legacy finished task", "committed WAL task title"))
        .collect();
    assert_eq!(
        after, expected_after,
        "all project, task, run, and transcript values survive apart from the committed WAL update"
    );

    store
        .with_connection(|connection| {
            let version: i64 =
                connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
            assert_eq!(version, 100);
            assert_v100_column(connection);
            let requester: Option<String> = connection.query_row(
                "SELECT requester_seat FROM tasks WHERE id=?1",
                [legacy.task.to_string()],
                |row| row.get(0),
            )?;
            assert_eq!(requester, None);
            let integrity: String =
                connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
            assert_eq!(integrity, "ok");
            let foreign_keys: i64 = connection.query_row(
                "SELECT COUNT(*) FROM pragma_foreign_key_check",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(foreign_keys, 0);
            let actual_metadata = schema_metadata(connection);
            let expected = Connection::open_in_memory().unwrap();
            expected.execute_batch(SCHEMA_V100).unwrap();
            assert_eq!(
                actual_metadata,
                schema_metadata(&expected),
                "all tables, columns, constraints, and index metadata match the candidate schema"
            );
            Ok(())
        })
        .unwrap();

    assert!(!legacy.path.with_file_name("hull.sqlite.v99.bak").exists());
    assert_eq!(std::fs::read(&backup).unwrap(), backup_bytes);
    let backup_reader =
        Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        backup_reader
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        98
    );
    assert_eq!(
        backup_reader
            .query_row(
                "SELECT title FROM tasks WHERE id=?1",
                [legacy.task.to_string()],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "Legacy finished task"
    );
    drop(reader);
    drop(connection);
    drop(store);
    let reopened =
        Connection::open_with_flags(&legacy.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        reopened
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        100
    );
    assert_eq!(
        reopened
            .query_row(
                "SELECT message_json FROM transcripts WHERE run_id=?1",
                [legacy.run.to_string()],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"legacy transcript\"}]}"
    );
    assert_eq!(
        reopened
            .query_row(
                "SELECT COUNT(*) FROM projects WHERE id=?1",
                [legacy.project.to_string()],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        reopened
            .query_row(
                "SELECT COUNT(*) FROM seats WHERE id=?1",
                [legacy.worker.to_string()],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[cfg(windows)]
#[test]
fn migration_failure_after_ddl_returns_typed_error_and_rolls_back_without_reset() {
    let directory = tempfile::tempdir().unwrap();
    let legacy = seed_v99(directory.path(), 99, HULL_APP_ID);
    let backup = legacy.path.with_file_name("hull.sqlite.v99.bak");
    std::fs::copy(&legacy.path, &backup).unwrap();
    let backup_bytes = std::fs::read(&backup).unwrap();
    let before_connection = Connection::open(&legacy.path).unwrap();
    let before_schema = schema_metadata(&before_connection);
    let before_rows = live_rows(&before_connection);
    before_connection
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(before_connection);
    let original_bytes = std::fs::read(&legacy.path).unwrap();

    let error = open_hull_database_with_migrator(&legacy.path, |connection| {
        migrate_schema_99_to_100_with(connection, || {
            Err(StoreError::Persistence(PersistenceError::MalformedRecord))
        })
    })
    .unwrap_err();
    assert!(matches!(
        error,
        StoreError::Open(crate::StoreOpenError::SchemaMigrationFailed {
            from_version: 99,
            to_version: 100,
            ..
        })
    ));
    assert_eq!(
        std::fs::read(&legacy.path).unwrap(),
        original_bytes,
        "failed DDL transaction leaves the main database bytes unchanged"
    );
    assert_eq!(std::fs::read(&backup).unwrap(), backup_bytes);
    assert!(!legacy.path.with_file_name("hull.sqlite.v99.1.bak").exists());

    let reopened =
        Connection::open_with_flags(&legacy.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        reopened
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        99
    );
    assert!(!has_requester_column(&reopened));
    assert_eq!(schema_metadata(&reopened), before_schema);
    assert_eq!(live_rows(&reopened), before_rows);
    let backup_reader =
        Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        backup_reader
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        99
    );
    assert_eq!(live_rows(&backup_reader), before_rows);
}

#[cfg(windows)]
#[test]
fn rejected_v99_migration_is_a_typed_error_and_preserves_the_live_database() {
    let directory = tempfile::tempdir().unwrap();
    let legacy = seed_v99(directory.path(), 99, HULL_APP_ID);
    let connection = Connection::open(&legacy.path).unwrap();
    connection.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE tasks; CREATE TABLE marker(value TEXT); INSERT INTO marker VALUES('untouched'); PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    drop(connection);
    let original_bytes = std::fs::read(&legacy.path).unwrap();
    let backup = legacy.path.with_file_name("hull.sqlite.v99.bak");
    std::fs::copy(&legacy.path, &backup).unwrap();
    let backup_bytes = std::fs::read(&backup).unwrap();

    let error = Store::open(&legacy.path).err().unwrap();
    assert!(matches!(
        error,
        StoreError::Open(crate::StoreOpenError::SchemaMigrationFailed {
            from_version: 99,
            to_version: 100,
            ..
        })
    ));
    assert_eq!(std::fs::read(&legacy.path).unwrap(), original_bytes);
    assert_eq!(std::fs::read(&backup).unwrap(), backup_bytes);
    let reopened =
        Connection::open_with_flags(&legacy.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        reopened
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        99
    );
    assert_eq!(
        reopened
            .query_row("SELECT value FROM marker", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "untouched"
    );
    assert!(legacy.path.with_file_name("hull.sqlite.v99.1.bak").exists() == false);
    let backup_reader =
        Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        backup_reader
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        99
    );
}

#[test]
fn other_versions_and_wrong_app_id_keep_existing_backup_reset_behavior() {
    for (version, app_id) in [(98, HULL_APP_ID), (101, HULL_APP_ID), (99, 0)] {
        let directory = tempfile::tempdir().unwrap();
        let legacy = seed_v99(directory.path(), version, app_id);
        let old_rows = {
            let connection = Connection::open(&legacy.path).unwrap();
            live_rows(&connection)
        };
        let store = Store::open(&legacy.path).unwrap();
        let expected_backup_name = format!("hull.sqlite.v{version}.bak");
        assert_eq!(store.moved_aside_as(), Some(expected_backup_name.as_str()));
        let backup = legacy.path.with_file_name(&expected_backup_name);
        assert!(backup.exists());
        let backup_connection =
            Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(live_rows(&backup_connection), old_rows);
        assert_eq!(
            backup_connection
                .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
                .unwrap(),
            version
        );
        store
            .with_connection(|connection| {
                assert_eq!(
                    connection
                        .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))?,
                    100
                );
                assert_v100_column(connection);
                let projects: i64 = connection.query_row(
                    "SELECT COUNT(*) FROM projects WHERE id=?1",
                    [legacy.project.to_string()],
                    |row| row.get(0),
                )?;
                assert_eq!(
                    projects, 0,
                    "fallback keeps the current fresh-store behavior"
                );
                Ok(())
            })
            .unwrap();
    }
}

fn has_requester_column(connection: &Connection) -> bool {
    let mut statement = connection.prepare("PRAGMA table_info(tasks)").unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .map(Result::unwrap)
        .any(|name| name == "requester_seat")
}
