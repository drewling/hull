use super::{
    BUSY_TIMEOUT, COORDINATOR_LOCK_RETRY_INTERVAL, COORDINATOR_LOCK_WAIT, CURRENT_SCHEMA_VERSION,
    SQLITE_MIN_VERSION, Store, StoreError, StoreInner,
};
use fs4::{FileExt, TryLockError};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

impl Store {
    /// Opens a local `SQLite` database and holds an exclusive coordinator lock until drop.
    ///
    /// # Errors
    ///
    /// Returns an error if the coordinator lock remains held for 500 ms, the linked `SQLite`
    /// version or durability settings are unsupported, the schema belongs to another Hull
    /// version, or opening the database fails.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::open_with_lock_wait(path, COORDINATOR_LOCK_WAIT)
    }

    /// Opens a local `SQLite` database, waiting up to `lock_wait` for its exclusive coordinator
    /// lock and holding that lock until drop.
    ///
    /// A zero duration makes the lock attempt immediate. Other lock errors are returned without
    /// retrying.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CoordinatorAlreadyRunning`] if the lock remains held for `lock_wait`,
    /// the linked `SQLite` version or durability settings are unsupported, the schema belongs to
    /// another Hull version, or opening the database fails.
    pub fn open_with_lock_wait(
        path: impl AsRef<Path>,
        lock_wait: Duration,
    ) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let lock_path = coordinator_lock_path(&path)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        acquire_coordinator_lock(&lock, lock_wait)?;

        let mut connection = Connection::open(&path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        if rusqlite::version_number() < SQLITE_MIN_VERSION {
            return Err(StoreError::SqliteTooOld {
                found: rusqlite::version().to_owned(),
            });
        }
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let foreign_keys: i64 =
            connection.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
        if foreign_keys != 1 {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        connection.execute_batch("PRAGMA journal_mode=WAL;")?;
        let journal_mode: String =
            connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        connection.pragma_update(None, "synchronous", "FULL")?;
        let synchronous: i64 =
            connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
        if synchronous != 2 {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        initialize_schema(&mut connection)?;
        Ok(Self {
            inner: Arc::new(StoreInner {
                connection: Mutex::new(connection),
                _coordinator_lock: lock,
            }),
        })
    }
}

fn initialize_schema(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    match version {
        CURRENT_SCHEMA_VERSION => return Ok(()),
        55 => {
            migrate_v55_to_v56(connection)?;
            return migrate_v56_to_v57(connection);
        }
        56 => return migrate_v56_to_v57(connection),
        0 => {}
        _ => return Err(StoreError::SchemaVersionMismatch),
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(include_str!("current_schema.sql"))?;
    create_staged_writes_schema(&transaction)?;
    provision_hull_lead(&transaction)?;
    transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

fn provision_hull_lead(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,NULL,'Hull','lead',?2) ON CONFLICT(id) DO NOTHING",
        rusqlite::params![
            hull_core::SeatId::HULL_LEAD.to_string(),
            hull_core::Timestamp::now()
                .as_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
        ],
    )?;
    let existing: (Option<String>, String) = transaction.query_row(
        "SELECT project_id,role FROM seats WHERE id=?1",
        [hull_core::SeatId::HULL_LEAD.to_string()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if existing.0.is_some() || existing.1 != "lead" {
        return Err(StoreError::SchemaVersionMismatch);
    }
    Ok(())
}

const STAGED_WRITES_SCHEMA_SQL: &str = r"
CREATE TABLE staged_writes(
    command_id TEXT PRIMARY KEY,
    batch_id TEXT,
    member_index INTEGER,
    mutation_round_id INTEGER REFERENCES project_mutation_rounds(id),
    discard_snapshot_on_rollback INTEGER NOT NULL DEFAULT 0 CHECK(discard_snapshot_on_rollback IN (0,1)),
    project_id TEXT NOT NULL REFERENCES projects(id),
    root_identity TEXT NOT NULL,
    run_id TEXT NOT NULL REFERENCES runs(id),
    path TEXT NOT NULL,
    expected_hash TEXT,
    new_hash TEXT,
    after_exists INTEGER NOT NULL DEFAULT 1 CHECK(after_exists IN (0,1)),
    batch_outcome TEXT CHECK(batch_outcome IN ('installed','rolled_back')),
    state TEXT NOT NULL CHECK(state IN ('pending','settled')),
    status TEXT CHECK(status IN ('installed','conflict','missing_stage','corrupt_stage')),
    observed_hash TEXT,
    conflict_reason TEXT CHECK(conflict_reason IN ('target_changed','post_install_hash_mismatch','project_root_changed','source_revision_changed')),
    undo_unavailable_round_id INTEGER REFERENCES project_mutation_rounds(id),
    source_entity_kind TEXT CHECK(source_entity_kind IS NULL OR source_entity_kind='seat'),
    source_entity_id TEXT,
    FOREIGN KEY(project_id,run_id) REFERENCES runs(project_id,id),
    CHECK((source_entity_kind IS NULL AND source_entity_id IS NULL) OR (source_entity_kind='seat' AND source_entity_id IS NOT NULL)),
    CHECK((batch_id IS NULL AND member_index IS NULL) OR (batch_id IS NOT NULL AND member_index >= 0)),
    CHECK((after_exists=1 AND new_hash IS NOT NULL) OR (after_exists=0 AND new_hash IS NULL))
);
CREATE INDEX staged_writes_by_project_state ON staged_writes(project_id,state);
CREATE UNIQUE INDEX staged_writes_by_batch_member ON staged_writes(batch_id,member_index) WHERE batch_id IS NOT NULL;
";

fn create_staged_writes_schema(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    transaction.execute_batch(STAGED_WRITES_SCHEMA_SQL)?;
    Ok(())
}

fn migrate_v55_to_v56(connection: &mut Connection) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "ALTER TABLE staged_writes RENAME TO staged_writes_v55;
         DROP INDEX IF EXISTS staged_writes_by_project_state;",
    )?;
    create_staged_writes_schema(&transaction)?;
    transaction.execute_batch(
        "INSERT INTO staged_writes(
             rowid,command_id,batch_id,member_index,mutation_round_id,discard_snapshot_on_rollback,
             project_id,root_identity,run_id,path,expected_hash,new_hash,after_exists,batch_outcome,
             state,status,observed_hash,conflict_reason,undo_unavailable_round_id,
             source_entity_kind,source_entity_id
         )
         SELECT rowid,command_id,NULL,NULL,NULL,0,project_id,root_identity,run_id,path,expected_hash,
                new_hash,1,NULL,state,status,observed_hash,conflict_reason,undo_unavailable_round_id,
                source_entity_kind,source_entity_id
           FROM staged_writes_v55;
         DROP TABLE staged_writes_v55;",
    )?;
    transaction.pragma_update(None, "user_version", 56)?;
    transaction.commit()?;
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "The schema rebuild stays adjacent to its exclusive transaction, rollback, and foreign-key restoration."
)]
fn migrate_v56_to_v57(connection: &mut Connection) -> Result<(), StoreError> {
    connection.pragma_update(None, "foreign_keys", "OFF")?;
    let migration_result = (|| {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE events_v57(
                 cursor INTEGER PRIMARY KEY AUTOINCREMENT,
                 event_id TEXT NOT NULL UNIQUE,
                 project_id TEXT REFERENCES projects(id),
                 payload TEXT NOT NULL,
                 CHECK(COALESCE(
                     (project_id IS NULL AND json_type(payload,'$.scope')='object' AND json(json_extract(payload,'$.scope'))='{\"kind\":\"owner_global\"}')
                     OR
                     (project_id IS NULL AND json_type(payload,'$.scope')='object' AND json(json_extract(payload,'$.scope'))='{\"kind\":\"host\"}' AND json_extract(payload,'$.actor.kind')='seat' AND json_extract(payload,'$.actor.id')='00000000-0000-4000-8000-000000000001')
                     OR
                     (project_id IS NOT NULL AND json_type(payload,'$.scope')='object' AND json_type(payload,'$.scope.kind') IS NULL AND json_type(payload,'$.scope.project')='text' AND json_extract(payload,'$.scope.project')=project_id),
                     0
                 ))
             );
             INSERT INTO events_v57(cursor,event_id,project_id,payload)
                 SELECT cursor,event_id,project_id,payload FROM events;
             DROP TABLE events;
             ALTER TABLE events_v57 RENAME TO events;

             CREATE TABLE runs_v57(
                 id TEXT PRIMARY KEY,
                 project_id TEXT REFERENCES projects(id),
                 task_id TEXT REFERENCES tasks(id),
                 context_json TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('running','interrupted','completed','failed','cancelled','uncertain')),
                 owner_seat TEXT NOT NULL,
                 owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                 source_queue_item_id TEXT REFERENCES queue_items(id),
                 current_attempt_id TEXT,
                 human_control_revision INTEGER NOT NULL DEFAULT 0 CHECK(human_control_revision >= 0),
                 UNIQUE(project_id,id),
                 CHECK(
                     (project_id IS NULL AND task_id IS NULL AND source_queue_item_id IS NULL
                         AND owner_seat='00000000-0000-4000-8000-000000000001'
                         AND json_extract(context_json,'$.run')=id
                         AND json_type(context_json,'$.task')='null'
                         AND json_type(context_json,'$.scope.kind')='text'
                         AND json_extract(context_json,'$.scope.kind')='host'
                         AND json_extract(context_json,'$.owner.seat')=owner_seat
                         AND json_extract(context_json,'$.owner.generation')=owner_generation)
                     OR
                     (project_id IS NOT NULL AND task_id IS NOT NULL
                         AND owner_seat!='00000000-0000-4000-8000-000000000001'
                         AND json_extract(context_json,'$.run')=id
                         AND json_type(context_json,'$.task')='text'
                         AND json_extract(context_json,'$.task')=task_id
                         AND json_type(context_json,'$.scope.kind') IS NULL
                         AND json_extract(context_json,'$.scope.project')=project_id
                         AND json_extract(context_json,'$.owner.seat')=owner_seat
                         AND json_extract(context_json,'$.owner.generation')=owner_generation)
                 )
             );
             INSERT INTO runs_v57(
                 id,project_id,task_id,context_json,state,owner_seat,owner_generation,
                 source_queue_item_id,current_attempt_id,human_control_revision
             )
                 SELECT id,project_id,task_id,context_json,state,owner_seat,owner_generation,
                        source_queue_item_id,current_attempt_id,human_control_revision
                   FROM runs;
             DROP TABLE runs;
             ALTER TABLE runs_v57 RENAME TO runs;

             CREATE TABLE seats_v57(
                 id TEXT PRIMARY KEY,
                 project_id TEXT REFERENCES projects(id),
                 name TEXT NOT NULL,
                 role TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 pod_id TEXT REFERENCES pods(id),
                 model_route_current_json TEXT,
                 model_route_pending_json TEXT,
                 model_route_revision INTEGER NOT NULL DEFAULT 0 CHECK(model_route_revision >= 0),
                 model_route_outcome TEXT CHECK(model_route_outcome IS NULL OR model_route_outcome IN ('applied','pending','superseded','cleared','failed')),
                 working_directory_revision INTEGER NOT NULL DEFAULT 0 CHECK(working_directory_revision >= 0),
                 working_directory_path TEXT,
                 CHECK((id='00000000-0000-4000-8000-000000000001' AND project_id IS NULL) OR (id!='00000000-0000-4000-8000-000000000001' AND project_id IS NOT NULL))
             );
             INSERT INTO seats_v57(
                 id,project_id,name,role,created_at,pod_id,model_route_current_json,
                 model_route_pending_json,model_route_revision,model_route_outcome,
                 working_directory_revision,working_directory_path
             )
                 SELECT id,project_id,name,role,created_at,pod_id,model_route_current_json,
                        model_route_pending_json,model_route_revision,model_route_outcome,
                        working_directory_revision,working_directory_path
                   FROM seats;
             DROP TABLE seats;
             ALTER TABLE seats_v57 RENAME TO seats;

             CREATE INDEX events_by_project_cursor ON events(project_id,cursor);
             CREATE INDEX runs_by_project_state ON runs(project_id,state);
             CREATE INDEX seats_by_project_created ON seats(project_id,created_at,id);
             CREATE INDEX seats_by_project_pod ON seats(project_id,pod_id,created_at,id);",
        )?;
        provision_hull_lead(&transaction)?;

        {
            let mut statement = transaction.prepare("PRAGMA foreign_key_check")?;
            let mut rows = statement.query([])?;
            if rows.next()?.is_some() {
                return Err(StoreError::SchemaVersionMismatch);
            }
        }

        transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
        transaction.commit()?;
        Ok(())
    })();
    let restore_result = connection.pragma_update(None, "foreign_keys", "ON");
    match (migration_result, restore_result) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error.into()),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn coordinator_lock_path(path: &Path) -> Result<PathBuf, std::io::Error> {
    let canonical_path = canonical_database_path(path, 0)?;
    let mut name = canonical_path.into_os_string();
    name.push(".lock");
    Ok(PathBuf::from(name))
}

fn canonical_database_path(path: &Path, symlink_depth: usize) -> Result<PathBuf, std::io::Error> {
    const MAX_SYMLINK_DEPTH: usize = 40;
    if symlink_depth > MAX_SYMLINK_DEPTH {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "database path exceeds the supported symlink depth",
        ));
    }

    let absolute_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    match std::fs::canonicalize(&absolute_path) {
        Ok(path) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(&absolute_path) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    let target = std::fs::read_link(&absolute_path)?;
                    let target = if target.is_absolute() {
                        target
                    } else {
                        absolute_path
                            .parent()
                            .unwrap_or(&absolute_path)
                            .join(target)
                    };
                    canonical_database_path(&target, symlink_depth + 1)
                }
                Ok(_) => Err(error),
                Err(metadata_error) if metadata_error.kind() == std::io::ErrorKind::NotFound => {
                    let file_name = absolute_path.file_name().ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "database path must name a file",
                        )
                    })?;
                    let parent = absolute_path.parent().unwrap_or(&absolute_path);
                    Ok(std::fs::canonicalize(parent)?.join(file_name))
                }
                Err(metadata_error) => Err(metadata_error),
            }
        }
        Err(error) => Err(error),
    }
}

fn acquire_coordinator_lock(lock: &File, lock_wait: Duration) -> Result<(), StoreError> {
    let started = Instant::now();
    let mut attempted = false;
    loop {
        if attempted && started.elapsed() >= lock_wait {
            return Err(StoreError::CoordinatorAlreadyRunning);
        }
        attempted = true;

        match FileExt::try_lock(lock) {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                let remaining = lock_wait.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(StoreError::CoordinatorAlreadyRunning);
                }
                std::thread::sleep(COORDINATOR_LOCK_RETRY_INTERVAL.min(remaining));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_v56_fixture(path: &Path, invalid_run_context: bool) {
        let connection = Connection::open(path).unwrap();
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .unwrap();
        connection
            .execute_batch(
                "CREATE TABLE projects(id TEXT PRIMARY KEY);
                 CREATE TABLE tasks(id TEXT PRIMARY KEY);
                 CREATE TABLE queue_items(id TEXT PRIMARY KEY);
                 CREATE TABLE pods(id TEXT PRIMARY KEY);
                 CREATE TABLE events(
                     cursor INTEGER PRIMARY KEY AUTOINCREMENT,
                     event_id TEXT NOT NULL UNIQUE,
                     project_id TEXT REFERENCES projects(id),
                     payload TEXT NOT NULL,
                     CHECK(COALESCE(
                         (project_id IS NULL AND json_type(payload,'$.scope')='object' AND json(json_extract(payload,'$.scope'))='{\"kind\":\"owner_global\"}')
                         OR
                         (project_id IS NOT NULL AND json_type(payload,'$.scope')='object' AND json_type(payload,'$.scope.kind') IS NULL AND json_type(payload,'$.scope.project')='text' AND json_extract(payload,'$.scope.project')=project_id),
                         0
                     ))
                 );
                 CREATE TABLE runs(
                     id TEXT PRIMARY KEY,
                     project_id TEXT NOT NULL REFERENCES projects(id),
                     task_id TEXT NOT NULL REFERENCES tasks(id),
                     context_json TEXT NOT NULL,
                     state TEXT NOT NULL CHECK(state IN ('running','interrupted','completed','failed','cancelled','uncertain')),
                     owner_seat TEXT NOT NULL,
                     owner_generation INTEGER NOT NULL CHECK(owner_generation > 0),
                     source_queue_item_id TEXT REFERENCES queue_items(id),
                     current_attempt_id TEXT,
                     human_control_revision INTEGER NOT NULL DEFAULT 0 CHECK(human_control_revision >= 0),
                     UNIQUE(project_id,id)
                 );
                 CREATE TABLE seats(
                     id TEXT PRIMARY KEY,
                     project_id TEXT NOT NULL REFERENCES projects(id),
                     name TEXT NOT NULL,
                     role TEXT NOT NULL,
                     created_at TEXT NOT NULL,
                     pod_id TEXT REFERENCES pods(id),
                     model_route_current_json TEXT,
                     model_route_pending_json TEXT,
                     model_route_revision INTEGER NOT NULL DEFAULT 0 CHECK(model_route_revision >= 0),
                     model_route_outcome TEXT CHECK(model_route_outcome IS NULL OR model_route_outcome IN ('applied','pending','superseded','cleared','failed')),
                     working_directory_revision INTEGER NOT NULL DEFAULT 0 CHECK(working_directory_revision >= 0),
                     working_directory_path TEXT
                 );
                 CREATE TABLE event_refs(event_cursor INTEGER NOT NULL REFERENCES events(cursor));
                 CREATE TABLE run_refs(run_id TEXT NOT NULL REFERENCES runs(id));
                 CREATE TABLE seat_refs(seat_id TEXT NOT NULL REFERENCES seats(id));

                 INSERT INTO projects VALUES('project-1');
                 INSERT INTO tasks VALUES('task-1');
                 INSERT INTO pods VALUES('pod-1');
                 INSERT INTO seats(id,project_id,name,role,created_at,pod_id)
                     VALUES('seat-1','project-1','Project seat','worker','2026-11-05T00:00:00Z','pod-1');
                 INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                     VALUES('run-1','project-1','task-1','{}','completed','seat-1',1);
                 INSERT INTO events(event_id,project_id,payload)
                     VALUES('event-1','project-1','{\"scope\":{\"project\":\"project-1\"},\"actor\":{\"kind\":\"seat\",\"id\":\"seat-1\"}}');
                 INSERT INTO event_refs VALUES(1);
                 INSERT INTO run_refs VALUES('run-1');
                 INSERT INTO seat_refs VALUES('seat-1');
                 PRAGMA user_version=56;",
            )
            .unwrap();
        let context = if invalid_run_context {
            r#"{"run":"run-1","task":"different-task","scope":{"project":"project-1"},"owner":{"seat":"seat-1","generation":1}}"#
        } else {
            r#"{"run":"run-1","task":"task-1","scope":{"project":"project-1"},"owner":{"seat":"seat-1","generation":1}}"#
        };
        connection
            .execute("UPDATE runs SET context_json=?1", [context])
            .unwrap();
    }

    #[test]
    fn open_rejects_a_store_from_another_hull_version() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("old-store.sqlite3");
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION + 1)
            .unwrap();
        drop(connection);

        let Err(error) = Store::open(&path) else {
            panic!("a different schema version must be rejected");
        };
        assert_eq!(
            error.to_string(),
            "This data folder was created by a different Hull version. Use a matching version or choose another data folder."
        );
        assert!(matches!(error, StoreError::SchemaVersionMismatch));

        let connection = Connection::open(&path).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION + 1);
    }

    #[test]
    fn fresh_store_provisions_one_stable_project_free_hull_lead() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let hull_lead_id = hull_core::SeatId::HULL_LEAD.to_string();

        let first_store = Store::open(&path).unwrap();
        let first_connection = Connection::open(&path).unwrap();
        let first_row: (Option<String>, String, String, String) = first_connection
            .query_row(
                "SELECT project_id,name,role,created_at FROM seats WHERE id=?1",
                [&hull_lead_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(first_row.0, None);
        assert_eq!(first_row.1, "Hull");
        assert_eq!(first_row.2, "lead");
        drop(first_connection);
        drop(first_store);

        let second_store = Store::open(&path).unwrap();
        let second_connection = Connection::open(&path).unwrap();
        let (row_count, second_row): (i64, (Option<String>, String, String, String)) =
            second_connection
                .query_row(
                    "SELECT COUNT(*), MIN(project_id), MIN(name), MIN(role), MIN(created_at) FROM seats WHERE id=?1",
                    [&hull_lead_id],
                    |row| {
                        Ok((
                            row.get(0)?,
                            (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?),
                        ))
                    },
                )
                .unwrap();
        assert_eq!(row_count, 1);
        assert_eq!(second_row, first_row);
        drop(second_connection);
        drop(second_store);
    }

    #[test]
    fn opening_v56_store_preserves_project_rows_and_foreign_key_children() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("v56.sqlite3");
        create_v56_fixture(&path, false);

        let store = Store::open(&path).unwrap();
        let connection = Connection::open(&path).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION);

        let run: (String, String, String, String, i64) = connection
            .query_row(
                "SELECT project_id,task_id,context_json,owner_seat,owner_generation
                   FROM runs WHERE id='run-1'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(run.0, "project-1");
        assert_eq!(run.1, "task-1");
        assert_eq!(
            run.2,
            r#"{"run":"run-1","task":"task-1","scope":{"project":"project-1"},"owner":{"seat":"seat-1","generation":1}}"#
        );
        assert_eq!(run.3, "seat-1");
        assert_eq!(run.4, 1);

        let seat: (String, String, String) = connection
            .query_row(
                "SELECT project_id,name,role FROM seats WHERE id='seat-1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(
            seat,
            ("project-1".into(), "Project seat".into(), "worker".into())
        );
        let event: String = connection
            .query_row(
                "SELECT payload FROM events WHERE event_id='event-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            event,
            r#"{"scope":{"project":"project-1"},"actor":{"kind":"seat","id":"seat-1"}}"#
        );

        for table in ["event_refs", "run_refs", "seat_refs"] {
            let query = format!("SELECT COUNT(*) FROM {table}");
            let count: i64 = connection.query_row(&query, [], |row| row.get(0)).unwrap();
            assert_eq!(count, 1, "child rows in {table} must survive the rebuild");
        }
        let mut foreign_key_check = connection.prepare("PRAGMA foreign_key_check").unwrap();
        let mut violations = foreign_key_check.query([]).unwrap();
        assert!(violations.next().unwrap().is_none());
        drop(violations);
        drop(foreign_key_check);
        let (lead_project, lead_count): (Option<String>, i64) = connection
            .query_row(
                "SELECT MIN(project_id),COUNT(*) FROM seats WHERE id=?1",
                [hull_core::SeatId::HULL_LEAD.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(lead_project, None);
        assert_eq!(lead_count, 1);

        drop(connection);
        drop(store);
    }

    #[test]
    fn invalid_v56_project_run_rolls_back_schema_rebuild_and_restores_foreign_keys() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("invalid-v56.sqlite3");
        create_v56_fixture(&path, true);

        let mut connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "foreign_keys", "ON")
            .unwrap();
        let error = migrate_v56_to_v57(&mut connection).unwrap_err();
        assert!(matches!(error, StoreError::Sqlite(_)));

        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let foreign_keys: i64 = connection
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .unwrap();
        let run_project: String = connection
            .query_row("SELECT project_id FROM runs WHERE id='run-1'", [], |row| {
                row.get(0)
            })
            .unwrap();
        let temporary_table_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name LIKE '%_v57'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, 56);
        assert_eq!(foreign_keys, 1);
        assert_eq!(run_project, "project-1");
        assert_eq!(temporary_table_count, 0);
        drop(connection);
    }
}
