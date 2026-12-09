use super::{
    BUSY_TIMEOUT, COORDINATOR_LOCK_RETRY_INTERVAL, COORDINATOR_LOCK_WAIT, CURRENT_SCHEMA_VERSION,
    HULL_APPLICATION_ID, SQLITE_MIN_VERSION, SeatId, Store, StoreError, StoreInner, parse_id,
};
use fs4::{FileExt, TryLockError};
use rusqlite::{Connection, Transaction, TransactionBehavior};
#[cfg(unix)]
use std::{
    ffi::CString,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
};

#[cfg(all(windows, feature = "update-recovery-test"))]
pub mod update_recovery;
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub enum PersistenceError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    Serialization(serde_json::Error),
    Poisoned,
    MalformedRecord,
}

impl std::fmt::Display for PersistenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Sqlite(_) | Self::Poisoned => {
                "Hull could not access its local data. Check that the data folder is available, then try again."
            }
            Self::Io(_) => "Hull could not access a local file. Check that it is available, then try again.",
            Self::Serialization(_) => {
                "Hull could not read or save local data. Check that the data folder is available, then try again."
            }
            Self::MalformedRecord => {
                "Hull could not read some saved project data. Check that the data folder is available, then try again."
            }
        })
    }
}

impl std::error::Error for PersistenceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(source) => Some(source),
            Self::Io(source) => Some(source),
            Self::Serialization(source) => Some(source),
            Self::Poisoned | Self::MalformedRecord => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(source: rusqlite::Error) -> Self {
        Self::Persistence(PersistenceError::Sqlite(source))
    }
}

impl From<std::io::Error> for StoreError {
    fn from(source: std::io::Error) -> Self {
        Self::Persistence(PersistenceError::Io(source))
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(source: serde_json::Error) -> Self {
        Self::Persistence(PersistenceError::Serialization(source))
    }
}

#[cfg(unix)]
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
    /// Returns [`crate::StoreOpenError::CoordinatorAlreadyRunning`] in [`StoreError::Open`]
    /// if the lock remains held for `lock_wait`. Also fails when the linked `SQLite` version
    /// or durability settings are unsupported, or the database cannot be opened.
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
            return Err(StoreError::Open(crate::StoreOpenError::SqliteTooOld {
                found: rusqlite::version().to_owned(),
            }));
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
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            };
            let hull_seat = parse_id(&id)?;
            crate::restart_interrupt::interrupt_unfinished(&transaction)?;
            transaction.commit()?;
            Ok(hull_seat)
        })();
        let hull_seat = result.map_err(|source| match moved_aside_as.as_ref() {
            Some(backup) => StoreError::Open(crate::StoreOpenError::DataReset {
                backup: backup.clone(),
                source: Box::new(source),
            }),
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

/// Opens an existing Hull database or preserves it before initializing unsupported schemas.
///
/// Backups preserve the database and its SQLite sidecars before the live files are removed.
fn open_hull_database(path: &Path) -> Result<(Connection, Option<String>), StoreError> {
    #[cfg(windows)]
    return open_hull_database_with_migrator(path, migrate_schema_99_to_100);
    #[cfg(not(windows))]
    open_hull_database_with_migrator(path)
}

fn open_hull_database_with_migrator(
    path: &Path,
    #[cfg(windows)] migrate: impl FnOnce(&mut Connection) -> Result<(), StoreError>,
) -> Result<(Connection, Option<String>), StoreError> {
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
    #[cfg(windows)]
    let mut connection = connection;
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
    #[cfg(windows)]
    if CURRENT_SCHEMA_VERSION == 100
        && application_id == HULL_APPLICATION_ID
        && schema_version == 99
    {
        migrate(&mut connection).map_err(|source| {
            StoreError::Open(crate::StoreOpenError::SchemaMigrationFailed {
                from_version: 99,
                to_version: 100,
                source: Box::new(source),
            })
        })?;
        return Ok((connection, None));
    }
    connection.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )?;
    drop(connection);
    let backup = move_database_aside(path, schema_version)?;
    let connection = Connection::open(path).map_err(|source| {
        StoreError::Open(crate::StoreOpenError::DataReset {
            backup: backup.clone(),
            source: Box::new(source.into()),
        })
    })?;
    Ok((connection, Some(backup)))
}

#[cfg(windows)]
fn migrate_schema_99_to_100(connection: &mut Connection) -> Result<(), StoreError> {
    migrate_schema_99_to_100_with(connection, || Ok(()))
}

#[cfg(windows)]
fn migrate_schema_99_to_100_with(
    connection: &mut Connection,
    before_commit: impl FnOnce() -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let application_id: i64 =
        transaction.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let schema_version: i64 =
        transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if application_id != HULL_APPLICATION_ID || schema_version != 99 {
        return Err(StoreError::Persistence(PersistenceError::MalformedRecord));
    }
    let columns = table_columns(&transaction, "tasks")?;
    if columns.iter().any(|name| name == "requester_seat") {
        return Err(StoreError::Persistence(PersistenceError::MalformedRecord));
    }
    transaction.execute_batch("ALTER TABLE tasks ADD COLUMN requester_seat TEXT;")?;
    transaction.pragma_update(None, "user_version", 100)?;
    before_commit()?;
    transaction.commit()?;
    Ok(())
}

#[cfg(windows)]
fn table_columns(connection: &Connection, table: &str) -> Result<Vec<String>, StoreError> {
    let table = quote_sql_identifier(table);
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    Ok(statement
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?)
}

#[cfg(windows)]
fn quote_sql_identifier(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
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
            restore_database(path, &backup, &sidecars).map_err(|source| {
                StoreError::Open(crate::StoreOpenError::DataReset {
                    backup: backup_name.clone(),
                    source: Box::new(source),
                })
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
            return Err(StoreError::Open(
                crate::StoreOpenError::CoordinatorAlreadyRunning,
            ));
        }
        attempted = true;

        match FileExt::try_lock(lock) {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                let remaining = lock_wait.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(StoreError::Open(
                        crate::StoreOpenError::CoordinatorAlreadyRunning,
                    ));
                }
                std::thread::sleep(COORDINATOR_LOCK_RETRY_INTERVAL.min(remaining));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, windows))]
mod schema_99_migration_tests;
