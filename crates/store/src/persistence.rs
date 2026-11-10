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
        let (mut connection, moved_aside_as) = open_hull_database(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )?;
        initialize_schema(&mut connection)?;
        Ok(Self {
            inner: Arc::new(StoreInner {
                connection: Mutex::new(connection),
                moved_aside_as,
                _coordinator_lock: lock,
            }),
        })
    }

    /// The file name the previous database was moved to when this open started fresh.
    pub fn moved_aside_as(&self) -> Option<&str> {
        self.inner.moved_aside_as.as_deref()
    }
}

/// Opens the database file, first moving any other non-empty file at that path aside.
///
/// Only reads happen before the file is moved, and it is renamed, never deleted.
fn open_hull_database(path: &Path) -> Result<(Connection, Option<String>), StoreError> {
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
    if is_empty
        || (application_id == HULL_APPLICATION_ID && schema_version == CURRENT_SCHEMA_VERSION)
    {
        return Ok((connection, None));
    }
    drop(connection);
    let backup = move_database_aside(path, schema_version)?;
    Ok((Connection::open(path)?, Some(backup)))
}

/// Renames the database and its WAL and SHM files to `<name>.v<version>.<UTC time>.bak*`, so no
/// backup is ever overwritten or deleted and uncheckpointed commits stay with their file.
/// Returns the backup's file name.
fn move_database_aside(path: &Path, schema_version: i64) -> Result<String, StoreError> {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%3fZ");
    let stem = format!(
        "{}.v{schema_version}.{stamp}",
        path.as_os_str().to_string_lossy()
    );
    let mut backup = PathBuf::from(format!("{stem}.bak"));
    for attempt in 2.. {
        if !backup.exists() {
            break;
        }
        backup = PathBuf::from(format!("{stem}-{attempt}.bak"));
    }
    std::fs::rename(path, &backup)?;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        let sidecar = PathBuf::from(sidecar);
        if sidecar.exists() {
            let mut target = backup.as_os_str().to_os_string();
            target.push(suffix);
            std::fs::rename(sidecar, target)?;
        }
    }
    Ok(backup
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default())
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
    fn open_moves_a_file_without_the_hull_id_aside_instead_of_rejecting_it() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch("CREATE TABLE preserved_data(value TEXT); INSERT INTO preserved_data VALUES('keep');")
            .unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
            .unwrap();
        drop(connection);

        let store = Store::open(&path).unwrap();
        let backup_name = store.moved_aside_as().unwrap().to_owned();
        assert!(backup_name.starts_with(&format!("hull.sqlite3.v{CURRENT_SCHEMA_VERSION}.")));
        drop(store);

        let marker: String = Connection::open(directory.path().join(backup_name))
            .unwrap()
            .query_row("SELECT value FROM preserved_data", [], |row| row.get(0))
            .unwrap();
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

    /// Leaves a Hull database at `older` whose newest commit lives only in the WAL.
    fn leave_uncheckpointed_older_database(path: &Path, older: i64) {
        let connection = Connection::open(path).unwrap();
        connection
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
                 CREATE TABLE preserved_data(value TEXT); INSERT INTO preserved_data VALUES('keep');",
            )
            .unwrap();
        connection
            .pragma_update(None, "application_id", HULL_APPLICATION_ID)
            .unwrap();
        connection
            .pragma_update(None, "user_version", older)
            .unwrap();
        // Closing the last connection would checkpoint the WAL into the main file.
        std::mem::forget(connection);
    }

    fn backups_in(directory: &Path) -> Vec<PathBuf> {
        let mut backups: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "bak"))
            .collect();
        backups.sort();
        backups
    }

    #[test]
    fn reset_keeps_every_backup_with_its_wal() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let older = CURRENT_SCHEMA_VERSION - 1;
        leave_uncheckpointed_older_database(&path, older);

        let store = Store::open(&path).unwrap();
        let backups = backups_in(directory.path());
        assert_eq!(backups.len(), 1);
        assert_eq!(
            store.moved_aside_as(),
            backups[0].file_name().unwrap().to_str()
        );
        drop(store);
        let kept: String = Connection::open(&backups[0])
            .unwrap()
            .query_row("SELECT value FROM preserved_data", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, "keep");

        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", older)
            .unwrap();
        drop(Store::open(&path).unwrap());
        assert_eq!(backups_in(directory.path()).len(), 2);
    }
}
