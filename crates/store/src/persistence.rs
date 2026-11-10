use super::{
    BUSY_TIMEOUT, COORDINATOR_LOCK_RETRY_INTERVAL, COORDINATOR_LOCK_WAIT, CURRENT_SCHEMA_VERSION,
    HULL_APPLICATION_ID, SQLITE_MIN_VERSION, Store, StoreError, StoreInner,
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
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut lock_name = path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(PathBuf::from(lock_name))?;
        acquire_coordinator_lock(&lock, lock_wait)?;

        if rusqlite::version_number() < SQLITE_MIN_VERSION {
            return Err(StoreError::SqliteTooOld {
                found: rusqlite::version().to_owned(),
            });
        }
        let (mut connection, reset_from_version) = open_hull_database(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )?;
        initialize_schema(&mut connection)?;
        Ok(Self {
            inner: Arc::new(StoreInner {
                connection: Mutex::new(connection),
                reset_from_version,
                _coordinator_lock: lock,
            }),
        })
    }

    /// The schema version of the database that was moved aside when this open started fresh.
    pub fn reset_from_version(&self) -> Option<i64> {
        self.inner.reset_from_version
    }
}

/// Opens the database file, first moving a Hull database of another schema version aside.
///
/// Only reads happen before the file is known to be Hull's, so a foreign file is left untouched.
fn open_hull_database(path: &Path) -> Result<(Connection, Option<i64>), StoreError> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let application_id: i64 =
        connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let schema_version: i64 =
        connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let is_empty: bool = connection.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master)",
        [],
        |row| row.get(0),
    )?;
    if application_id != HULL_APPLICATION_ID {
        if is_empty {
            return Ok((connection, None));
        }
        return Err(StoreError::SchemaVersionMismatch);
    }
    if schema_version == CURRENT_SCHEMA_VERSION {
        return Ok((connection, None));
    }
    connection
        .close()
        .map_err(|(_, error)| StoreError::Sqlite(error))?;
    move_database_aside(path, schema_version)?;
    Ok((Connection::open(path)?, Some(schema_version)))
}

/// Renames the database to `<name>.v<version>.bak`, keeping only that one backup.
fn move_database_aside(path: &Path, schema_version: i64) -> Result<(), StoreError> {
    let backup_prefix = format!("{}.v", path.as_os_str().to_string_lossy());
    let backup = PathBuf::from(format!("{backup_prefix}{schema_version}.bak"));
    std::fs::rename(path, &backup)?;
    // The sidecars are only dropped once the main file is safely renamed; the clean close above
    // already folded the WAL into it.
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        match std::fs::remove_file(PathBuf::from(sidecar)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    for entry in std::fs::read_dir(parent)?.flatten() {
        let stale = entry.path();
        if stale != backup
            && let Some(name) = stale.to_str()
            && name.starts_with(&backup_prefix)
            && name.ends_with(".bak")
        {
            std::fs::remove_file(stale)?;
        }
    }
    Ok(())
}

fn initialize_schema(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version == CURRENT_SCHEMA_VERSION {
        return Ok(());
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(include_str!("current_schema.sql"))?;
    provision_hull_lead(&transaction)?;
    transaction.pragma_update(None, "application_id", HULL_APPLICATION_ID)?;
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
    fn reopening_a_hull_database_at_an_older_schema_moves_it_aside_and_starts_fresh() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let older = CURRENT_SCHEMA_VERSION - 1;
        drop(Store::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", older)
            .unwrap();
        let stale_backup = directory.path().join("hull.sqlite3.v3.bak");
        std::fs::write(&stale_backup, "old").unwrap();

        let store = Store::open(&path).unwrap();
        assert_eq!(store.reset_from_version(), Some(older));
        drop(store);

        let backup = directory.path().join(format!("hull.sqlite3.v{older}.bak"));
        let backup_version: i64 = Connection::open(&backup)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(backup_version, older);
        assert!(!stale_backup.exists());
        assert_eq!(Store::open(&path).unwrap().reset_from_version(), None);
    }
}
