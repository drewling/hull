use super::{
    BUSY_TIMEOUT, COORDINATOR_LOCK_RETRY_INTERVAL, COORDINATOR_LOCK_WAIT, SQLITE_MIN_VERSION,
    Store, StoreError, StoreInner, migrate,
};
use fs4::{FileExt, TryLockError};
use rusqlite::Connection;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
#[cfg(unix)]
use std::{
    fs::{self, DirBuilder, Metadata},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
};

impl Store {
    /// Opens a local `SQLite` database and holds an exclusive coordinator lock until drop.
    /// On Unix, a second private sidecar lock keyed by device and inode also covers hard-link
    /// aliases without interfering with SQLite's own database-file locks.
    ///
    /// # Errors
    ///
    /// Returns an error if the coordinator lock remains held for 500 ms, the linked `SQLite`
    /// version or durability settings are unsupported, or opening and migrating the database
    /// fails.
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
    /// the linked `SQLite` version or durability settings are unsupported, or opening and
    /// migrating the database fails.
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
        let database_path = canonical_database_path(&path, 0)?;
        let lock_started = Instant::now();
        let lock_path = coordinator_lock_path(&database_path);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        acquire_coordinator_lock(&lock, lock_wait)?;

        #[cfg(unix)]
        let database_identity_lock = {
            // Keep coordinator locking on separate files. SQLite owns locking on the database.
            let database_file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&database_path)?;
            let identity_lock_path = coordinator_identity_lock_path(&database_file.metadata()?)?;
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .mode(0o600)
                .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
                .open(identity_lock_path)?;
            let remaining = lock_wait.saturating_sub(lock_started.elapsed());
            acquire_coordinator_lock(&file, remaining)?;
            drop(database_file);
            Some(file)
        };
        #[cfg(not(unix))]
        let database_identity_lock: Option<File> = None;

        let mut connection = Connection::open(&database_path)?;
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
        let journal_mode: String =
            connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        connection.pragma_update(None, "synchronous", "FULL")?;
        let synchronous: i64 =
            connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
        if synchronous != 2 {
            return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
        }
        migrate(&mut connection)?;
        Ok(Self {
            inner: Arc::new(StoreInner {
                connection: Mutex::new(connection),
                recovery_gate: Mutex::new(super::recovery_gate::RecoveryGate::default()),
                _coordinator_lock: lock,
                _database_identity_lock: database_identity_lock,
                path,
            }),
        })
    }
}

fn coordinator_lock_path(canonical_path: &Path) -> PathBuf {
    let mut name = canonical_path.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

#[cfg(unix)]
fn coordinator_identity_lock_path(metadata: &Metadata) -> Result<PathBuf, std::io::Error> {
    // geteuid has no preconditions and returns the current process's effective user ID.
    let uid = unsafe { libc::geteuid() };
    let directory = std::env::temp_dir().join(format!("hull-store-coordinator-{uid}"));
    match DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }

    let directory_metadata = fs::symlink_metadata(&directory)?;
    if !directory_metadata.file_type().is_dir()
        || directory_metadata.uid() != uid
        || directory_metadata.mode() & 0o077 != 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "coordinator lock directory is not private to the current user",
        ));
    }

    Ok(directory.join(format!("{:x}-{:x}.lock", metadata.dev(), metadata.ino())))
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
