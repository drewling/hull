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
    /// version or durability settings are unsupported, a mismatched database cannot be safely
    /// identified as the Hull Store in its data directory, or opening the database fails.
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
    /// the linked `SQLite` version or durability settings are unsupported, a mismatched database
    /// cannot be safely identified as the Hull Store in its data directory, or opening the database
    /// fails.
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
        let schema_version: i64 =
            connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if schema_version != 0 && schema_version != CURRENT_SCHEMA_VERSION {
            if !is_hull_store(&connection, schema_version)? {
                return Err(StoreError::SchemaVersionMismatch);
            }

            let database_path = hull_database_path_in_data_directory(&path)?;
            connection
                .close()
                .map_err(|(_, error)| StoreError::Sqlite(error))?;
            remove_if_present(&sqlite_sidecar_path(&database_path, "-wal"))?;
            remove_if_present(&sqlite_sidecar_path(&database_path, "-shm"))?;
            std::fs::remove_file(&database_path)?;

            connection = Connection::open(&path)?;
            connection.busy_timeout(BUSY_TIMEOUT)?;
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

const HULL_LEAD_SCHEMA_VERSION: i64 = 57;

fn is_hull_store(connection: &Connection, schema_version: i64) -> Result<bool, StoreError> {
    // Schema v57 introduced Hull's stable, project-free lead row. Older databases have no
    // persisted Hull-specific identity, so their table names and user_version are insufficient.
    if schema_version < HULL_LEAD_SCHEMA_VERSION {
        return Ok(false);
    }

    let required_columns: &[(&str, &[&str])] = &[
        ("events", &["cursor", "event_id", "project_id", "payload"]),
        ("projects", &["id", "name"]),
        ("receipts", &["command_id", "receipt_json"]),
        ("seats", &["id", "project_id", "name", "role", "created_at"]),
    ];
    for &(table, required) in required_columns {
        let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
        let columns = statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        if !required
            .iter()
            .all(|required| columns.iter().any(|column| column.as_str() == *required))
        {
            return Ok(false);
        }
    }
    let hull_lead_exists: bool = connection.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM seats
            WHERE id=?1 AND project_id IS NULL AND name='Hull' AND role='lead'
        )",
        [hull_core::SeatId::HULL_LEAD.to_string()],
        |row| row.get(0),
    )?;
    Ok(hull_lead_exists)
}

fn hull_database_path_in_data_directory(path: &Path) -> Result<PathBuf, StoreError> {
    let database_path = canonical_database_path(path, 0)?;
    let requested_directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let data_directory = std::fs::canonicalize(requested_directory)?;
    if database_path.parent() != Some(data_directory.as_path()) {
        return Err(StoreError::SchemaVersionMismatch);
    }
    Ok(database_path)
}

fn sqlite_sidecar_path(database_path: &Path, suffix: &str) -> PathBuf {
    let mut path = database_path.as_os_str().to_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

fn remove_if_present(path: &Path) -> Result<(), StoreError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn initialize_schema(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    match version {
        CURRENT_SCHEMA_VERSION => return Ok(()),
        0 => {}
        _ => return Err(StoreError::SchemaVersionMismatch),
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(include_str!("current_schema.sql"))?;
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

    fn create_old_schema_fixture(path: &Path) {
        let connection = Connection::open(path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE preserved_data(value TEXT NOT NULL);
                 INSERT INTO preserved_data VALUES('keep');
                 PRAGMA user_version=56;",
            )
            .unwrap();
    }

    #[test]
    fn open_does_not_remove_an_unrecognized_database_with_hull_table_names() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("old-store.sqlite3");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE events(cursor INTEGER, event_id TEXT, project_id TEXT, payload TEXT);
                 CREATE TABLE projects(id TEXT, name TEXT);
                 CREATE TABLE receipts(command_id TEXT, receipt_json TEXT);
                 CREATE TABLE seats(id TEXT, project_id TEXT, name TEXT, role TEXT, created_at TEXT);
                 CREATE TABLE preserved_data(value TEXT NOT NULL);
                 INSERT INTO preserved_data VALUES('keep');",
            )
            .unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION - 1)
            .unwrap();
        drop(connection);

        let Err(error) = Store::open(&path) else {
            panic!("a different schema version must be rejected");
        };
        assert_eq!(
            error.to_string(),
            "Hull could not safely open this data folder. Its contents were not changed."
        );
        assert!(matches!(error, StoreError::SchemaVersionMismatch));

        let connection = Connection::open(&path).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let marker: String = connection
            .query_row("SELECT value FROM preserved_data", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION - 1);
        assert_eq!(marker, "keep");
    }

    #[test]
    fn opening_a_mismatched_hull_store_recreates_only_the_store() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let unrelated_path = directory.path().join("keep.txt");
        std::fs::write(&unrelated_path, "keep").unwrap();
        let project = hull_core::ProjectId::new();
        let store = Store::open(&path).unwrap();
        store
            .create_project(hull_core::CommandId::new(), project, "Old project")
            .unwrap();
        drop(store);

        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch("ALTER TABLE receipts ADD COLUMN payload_hash TEXT NOT NULL DEFAULT '';")
            .unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION - 1)
            .unwrap();
        drop(connection);

        let store = Store::open(&path).unwrap();
        let connection = Connection::open(&path).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let project_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION);
        assert_eq!(project_count, 0);
        assert_eq!(std::fs::read_to_string(unrelated_path).unwrap(), "keep");
        drop(connection);
        drop(store);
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
    fn second_store_writer_fails_closed_until_coordinator_lock_is_released() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let first_store = Store::open(&path).unwrap();

        let Err(error) = Store::open_with_lock_wait(&path, Duration::ZERO) else {
            panic!("a second Store writer must not open the same data folder");
        };
        assert!(matches!(error, StoreError::CoordinatorAlreadyRunning));

        drop(first_store);
        let reopened = Store::open_with_lock_wait(&path, Duration::ZERO);
        assert!(reopened.is_ok());
    }

    #[test]
    fn opening_unrecognized_v56_database_preserves_its_contents() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("v56.sqlite3");
        create_old_schema_fixture(&path);

        let Err(error) = Store::open(&path) else {
            panic!("v56 Store schema must be rejected");
        };
        assert!(matches!(error, StoreError::SchemaVersionMismatch));

        let connection = Connection::open(&path).unwrap();
        let version: i64 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let marker: String = connection
            .query_row("SELECT value FROM preserved_data", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 56);
        assert_eq!(marker, "keep");
    }
}
