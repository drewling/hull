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
    if version == CURRENT_SCHEMA_VERSION {
        return Ok(());
    }
    if version == PREVIOUS_SCHEMA_VERSION {
        return migrate_v55_to_v56(connection);
    }
    if version != 0 {
        return Err(StoreError::SchemaVersionMismatch);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(include_str!("current_schema.sql"))?;
    create_staged_writes_schema(&transaction)?;
    transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

const PREVIOUS_SCHEMA_VERSION: i64 = 55;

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
    transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    transaction.commit()?;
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

    #[test]
    fn open_rejects_a_store_from_another_hull_version() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("old-store.sqlite3");
        let connection = Connection::open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION - 2)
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
        assert_eq!(version, CURRENT_SCHEMA_VERSION - 2);
    }
}
