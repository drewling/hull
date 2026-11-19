use super::{
    BUSY_TIMEOUT, COORDINATOR_LOCK_RETRY_INTERVAL, COORDINATOR_LOCK_WAIT, CURRENT_SCHEMA_VERSION,
    HULL_APPLICATION_ID, SQLITE_MIN_VERSION, SeatId, Store, StoreError, StoreInner, parse_id,
};
use fs4::{FileExt, TryLockError};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use std::{
    ffi::CString,
    fs::{File, OpenOptions},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

impl crate::cursor_signing::CursorKeyFile {
    /// Opens the database directory without following any path-component symlinks.
    pub(crate) fn open_for_database(database_path: &Path) -> std::io::Result<Self> {
        let database_path = std::fs::canonicalize(database_path)?;
        let parent = database_path.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "database has no parent")
        })?;
        let expected = std::fs::metadata(parent)?;
        let directory = crate::cursor_signing::open_directory(parent)?;
        let actual = directory.metadata()?;
        if expected.dev() != actual.dev() || expected.ino() != actual.ino() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "database directory changed while opening cursor key location",
            ));
        }
        let mut name = database_path
            .file_name()
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "database has no name")
            })?
            .as_bytes()
            .to_vec();
        name.extend_from_slice(crate::cursor_signing::KEY_SUFFIX.as_bytes());
        let name = CString::new(name).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid database name")
        })?;
        Ok(Self { directory, name })
    }
}

impl Store {
    /// Opens a local `SQLite` database and holds an exclusive coordinator lock until drop.
    ///
    /// # Errors
    ///
    /// Returns an error if the coordinator lock remains held for 500 ms, the linked `SQLite`
    /// version or durability settings are unsupported, or opening the database fails.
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
    /// the linked `SQLite` version or durability settings are unsupported, or opening the database
    /// fails.
    fn open_with_lock_wait(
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
        let result = (|| -> Result<SeatId, StoreError> {
            connection.busy_timeout(BUSY_TIMEOUT)?;
            connection.execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
            )?;
            initialize_schema(&mut connection)?;
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (id, count): (Option<String>, i64) = transaction.query_row(
                "SELECT MIN(id), COUNT(*) FROM seats WHERE project_id IS NULL AND role='lead'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let Some(id) = id.filter(|_| count == 1) else {
                return Err(StoreError::MalformedRecord);
            };
            let hull_seat = parse_id(&id)?;
            crate::restart_interrupt::interrupt_unfinished(&transaction)?;
            transaction.commit()?;
            Ok(hull_seat)
        })();
        let hull_seat = result.map_err(|source| match moved_aside_as.as_ref() {
            Some(backup) => StoreError::DataReset {
                backup: backup.clone(),
                source: Box::new(source),
            },
            None => source,
        })?;
        let cursor_key_file = crate::cursor_signing::CursorKeyFile::open_for_database(path).ok();
        Ok(Self {
            inner: Arc::new(StoreInner {
                hull_seat,
                cursor_key_file,
                connection: Mutex::new(connection),
                moved_aside_as,
                _coordinator_lock: lock,
            }),
        })
    }

    /// The unique project-free Hull seat identified when this Store was opened.
    #[must_use]
    pub fn hull_seat_id(&self) -> SeatId {
        self.inner.hull_seat
    }

    /// Preserved database backups, including a reset interrupted before its notice was shown.
    pub fn moved_aside_as(&self) -> Option<&str> {
        self.inner.moved_aside_as.as_deref()
    }
}

/// Opens the database file, first moving any other non-empty file at that path aside.
///
/// Backups preserve the database and its SQLite sidecars before the live files are removed.
fn open_hull_database(path: &Path) -> Result<(Connection, Option<String>), StoreError> {
    if !path.try_exists()? {
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = path.as_os_str().to_os_string();
            sidecar.push(suffix);
            if PathBuf::from(sidecar).try_exists()? {
                return Err(std::io::Error::other(
                    "orphaned Hull data requires recovery before opening",
                )
                .into());
            }
        }
        if !database_backups(path)?.is_empty() {
            return Err(std::io::Error::other(
                "orphaned Hull data requires recovery before opening",
            )
            .into());
        }
    }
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
        let backups = database_backups(path)?;
        let preserved = (!backups.is_empty()).then(|| backups.join(", "));
        return Ok((connection, preserved));
    }
    drop(connection);
    let backup = move_database_aside(path, schema_version)?;
    let connection = Connection::open(path).map_err(|source| StoreError::DataReset {
        backup: backup.clone(),
        source: Box::new(source.into()),
    })?;
    Ok((connection, Some(backup)))
}

fn database_backups(path: &Path) -> Result<Vec<String>, StoreError> {
    let Some(name) = path.file_name() else {
        return Ok(Vec::new());
    };
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let prefix = format!("{}.v", name.to_string_lossy());
    let mut backups = Vec::new();
    for entry in std::fs::read_dir(parent.unwrap_or_else(|| Path::new(".")))? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with(&prefix) && name.ends_with(".bak") {
            backups.push(name);
        }
    }
    backups.sort();
    Ok(backups)
}

/// Moves the database and its WAL and SHM files without overwriting existing backups.
fn move_database_aside(path: &Path, schema_version: i64) -> Result<String, StoreError> {
    let backup = PathBuf::from(format!(
        "{}.v{schema_version}.bak",
        path.as_os_str().to_string_lossy()
    ));
    for suffix in ["", "-wal", "-shm"] {
        let mut target = backup.as_os_str().to_os_string();
        target.push(suffix);
        if PathBuf::from(target).try_exists()? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "a database backup already exists",
            )
            .into());
        }
    }
    let mut sidecars = Vec::new();
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        let sidecar = PathBuf::from(sidecar);
        if sidecar.try_exists()? {
            let mut target = backup.as_os_str().to_os_string();
            target.push(suffix);
            sidecars.push((sidecar, PathBuf::from(target)));
        }
    }
    let backup_name = backup
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut linked = Vec::new();
    for (source, target) in sidecars
        .iter()
        .chain(std::iter::once(&(path.to_path_buf(), backup.clone())))
    {
        if let Err(error) = std::fs::hard_link(source, target) {
            for created in linked {
                std::fs::remove_file(created)?;
            }
            return Err(error.into());
        }
        linked.push(target.clone());
    }
    if let Err(error) = std::fs::remove_file(path) {
        for created in linked {
            std::fs::remove_file(created)?;
        }
        return Err(error.into());
    }
    for (source, _) in &sidecars {
        if let Err(error) = std::fs::remove_file(source) {
            restore_database(path, &backup, &sidecars).map_err(|source| StoreError::DataReset {
                backup: backup_name.clone(),
                source: Box::new(source),
            })?;
            return Err(error.into());
        }
    }
    Ok(backup_name)
}

fn restore_database(
    path: &Path,
    backup: &Path,
    sidecars: &[(PathBuf, PathBuf)],
) -> Result<(), StoreError> {
    for (source, target) in sidecars {
        if !source.try_exists()? {
            std::fs::hard_link(target, source)?;
        }
    }
    std::fs::hard_link(backup, path)?;
    for (_, target) in sidecars {
        std::fs::remove_file(target)?;
    }
    std::fs::remove_file(backup)?;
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
        "INSERT INTO seats(id,project_id,name,role,created_at) VALUES(?1,NULL,'Hull','lead',?2)",
        rusqlite::params![
            hull_core::SeatId::HULL_LEAD.to_string(),
            hull_core::Timestamp::now().to_string(),
        ],
    )?;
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
    use crate::NewRun;
    use hull_core::{CommandId, ProjectId, RunId, RunState, RunTarget, TaskId};

    #[test]
    fn reopening_after_reset_keeps_the_preserved_data_notice() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let previous_version = CURRENT_SCHEMA_VERSION - 1;
        let backup_name = format!("hull.sqlite3.v{previous_version}.bak");
        let backup = directory.path().join(&backup_name);
        std::fs::write(&backup, b"preserved database").unwrap();
        std::fs::File::create(&path).unwrap();

        let store = Store::open(&path).unwrap();
        assert_eq!(store.moved_aside_as(), Some(backup_name.as_str()));
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.moved_aside_as(), Some(backup_name.as_str()));
        assert_eq!(std::fs::read(backup).unwrap(), b"preserved database");
    }

    #[test]
    fn reopening_current_schema_preserves_inert_mutation_snapshot_bytes() {
        fn mutation_schema(connection: &Connection) -> Vec<(String, Option<String>)> {
            connection
                .prepare(
                    "SELECT name,sql FROM sqlite_master
                      WHERE name IN ('project_mutation_rounds','project_mutation_snapshots',
                                     'project_mutation_rounds_by_seat',
                                     'project_mutation_snapshots_by_round')
                      ORDER BY name",
                )
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        }

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let project_root = directory.path().join("project");
        std::fs::create_dir(&project_root).unwrap();
        let store = Store::open(&path).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        let run = RunId::new();
        let command_id = CommandId::from_uuid(Default::default());
        store
            .create_project(command_id, project, "History", &project_root)
            .unwrap();
        store
            .create_seat(command_id, project, seat, "Worker", "worker")
            .unwrap();
        store
            .create_task(command_id, project, task, "Saved task", seat)
            .unwrap();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Project { project, task },
                seat,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        store
            .finish_run(run, RunState::Completed, seat, None)
            .unwrap();
        drop(store);

        let connection = Connection::open(&path).unwrap();
        let fresh_schema = mutation_schema(&connection);
        assert_eq!(fresh_schema.len(), 4);
        connection
            .execute(
                "INSERT INTO project_mutation_rounds
                 (id,project_id,seat_id,run_id,tool_round,root_identity,state)
                 VALUES(41,?1,?2,?3,1,'old-root','available')",
                rusqlite::params![project.to_string(), seat.to_string(), run.to_string()],
            )
            .unwrap();
        let before_bytes = b"\0historical snapshot\xff";
        connection
            .execute(
                "INSERT INTO project_mutation_snapshots
                 (id,round_id,path,before_exists,before_bytes,before_hash,after_hash,state)
                 VALUES(57,41,'stored-record',1,?1,'before-hash','after-hash','pending')",
                [before_bytes],
            )
            .unwrap();
        drop(connection);

        let store = Store::open(&path).unwrap();
        let connection = Connection::open(&path).unwrap();
        let (stored_bytes, state): (Vec<u8>, String) = connection
            .query_row(
                "SELECT before_bytes,state FROM project_mutation_snapshots WHERE id=57",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_bytes, before_bytes);
        assert_eq!(state, "pending");
        assert_eq!(mutation_schema(&connection), fresh_schema);
        assert_eq!(
            connection
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            CURRENT_SCHEMA_VERSION
        );
        drop(connection);
        drop(store);

        let reopened = Store::open(&path).unwrap();
        let connection = Connection::open(&path).unwrap();
        let (stored_bytes, state): (Vec<u8>, String) = connection
            .query_row(
                "SELECT before_bytes,state FROM project_mutation_snapshots WHERE id=57",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_bytes, before_bytes);
        assert_eq!(state, "pending");
        assert_eq!(mutation_schema(&connection), fresh_schema);
        drop(connection);
        drop(reopened);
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
    fn bootstrap_resolves_the_project_free_lead_without_a_fixed_uuid() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        drop(Store::open(&path).unwrap());
        let replacement = SeatId::new();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "UPDATE seats SET id=?1 WHERE project_id IS NULL AND role='lead'",
                [replacement.to_string()],
            )
            .unwrap();
        drop(connection);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.hull_seat_id(), replacement);
    }

    #[test]
    fn bootstrap_rejects_missing_hull_lead_without_replacing_data() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        drop(Store::open(&path).unwrap());
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "DELETE FROM seats WHERE project_id IS NULL AND role='lead'",
                [],
            )
            .unwrap();
        drop(connection);
        assert!(matches!(
            Store::open(&path),
            Err(StoreError::MalformedRecord)
        ));
        let connection = Connection::open(&path).unwrap();
        let count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM seats WHERE project_id IS NULL AND role='lead'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn project_free_hull_lead_is_unique() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        drop(Store::open(&path).unwrap());
        let connection = Connection::open(&path).unwrap();
        assert!(connection.execute(
            "INSERT INTO seats(id, project_id, name, role, created_at) VALUES(?1, NULL, 'Duplicate', 'lead', ?2)",
            rusqlite::params![SeatId::new().to_string(), hull_core::Timestamp::now().to_string()],
        ).is_err());
        drop(connection);
        assert!(Store::open(&path).is_ok());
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

    #[test]
    fn reset_moves_the_old_database_and_its_wal_to_a_versioned_backup() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let older = CURRENT_SCHEMA_VERSION - 1;
        leave_uncheckpointed_older_database(&path, older);

        let store = Store::open(&path).unwrap();
        let backup_name = format!("hull.sqlite3.v{older}.bak");
        assert_eq!(store.moved_aside_as(), Some(backup_name.as_str()));
        drop(store);
        let kept: String = Connection::open(directory.path().join(backup_name))
            .unwrap()
            .query_row("SELECT value FROM preserved_data", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, "keep");
    }

    #[test]
    fn sidecar_backup_collision_leaves_originals_and_allows_retry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let wal = directory.path().join("hull.sqlite3-wal");
        let shm = directory.path().join("hull.sqlite3-shm");
        let backup = directory.path().join("hull.sqlite3.v76.bak");
        let backup_wal = directory.path().join("hull.sqlite3.v76.bak-wal");
        let backup_shm = directory.path().join("hull.sqlite3.v76.bak-shm");
        std::fs::write(&path, b"database").unwrap();
        std::fs::write(&wal, b"wal").unwrap();
        std::fs::write(&shm, b"shm").unwrap();
        std::fs::write(&backup_shm, b"earlier backup").unwrap();

        assert!(move_database_aside(&path, 76).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"database");
        assert_eq!(std::fs::read(&wal).unwrap(), b"wal");
        assert_eq!(std::fs::read(&shm).unwrap(), b"shm");
        assert_eq!(std::fs::read(&backup_shm).unwrap(), b"earlier backup");
        assert!(!backup.exists());
        assert!(!backup_wal.exists());

        std::fs::remove_file(&backup_shm).unwrap();
        assert_eq!(
            move_database_aside(&path, 76).unwrap(),
            "hull.sqlite3.v76.bak"
        );
        assert_eq!(std::fs::read(backup).unwrap(), b"database");
        assert_eq!(std::fs::read(backup_wal).unwrap(), b"wal");
        assert_eq!(std::fs::read(backup_shm).unwrap(), b"shm");
    }

    #[test]
    fn interrupted_sidecar_removal_restores_originals_before_retry() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let wal = directory.path().join("hull.sqlite3-wal");
        let shm = directory.path().join("hull.sqlite3-shm");
        let backup = directory.path().join("hull.sqlite3.v76.bak");
        let backup_wal = directory.path().join("hull.sqlite3.v76.bak-wal");
        let backup_shm = directory.path().join("hull.sqlite3.v76.bak-shm");
        std::fs::write(&backup, b"database").unwrap();
        std::fs::write(&backup_wal, b"wal").unwrap();
        std::fs::write(&backup_shm, b"shm").unwrap();
        std::fs::hard_link(&backup_shm, &shm).unwrap();
        let sidecars = [(wal.clone(), backup_wal), (shm.clone(), backup_shm)];

        restore_database(&path, &backup, &sidecars).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"database");
        assert_eq!(std::fs::read(&wal).unwrap(), b"wal");
        assert_eq!(std::fs::read(&shm).unwrap(), b"shm");
        assert_eq!(
            move_database_aside(&path, 76).unwrap(),
            "hull.sqlite3.v76.bak"
        );
    }

    #[test]
    fn orphaned_sidecars_block_fresh_store_until_recovered() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let wal = directory.path().join("hull.sqlite3-wal");
        std::fs::write(&wal, b"preserved wal").unwrap();

        assert!(matches!(Store::open(&path), Err(StoreError::Io(_))));
        assert!(!path.exists());
        assert_eq!(std::fs::read(&wal).unwrap(), b"preserved wal");
        std::fs::remove_file(wal).unwrap();
        assert!(Store::open(path).is_ok());
    }

    #[test]
    fn orphaned_backup_blocks_a_fresh_store_when_no_sidecars_remain() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hull.sqlite3");
        let backup = directory.path().join("hull.sqlite3.v76.bak");
        std::fs::write(&backup, b"preserved database").unwrap();

        assert!(matches!(Store::open(&path), Err(StoreError::Io(_))));
        assert!(!path.exists());
        assert_eq!(std::fs::read(backup).unwrap(), b"preserved database");
    }
}
