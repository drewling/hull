#[cfg(windows)]
pub mod update_recovery;

use super::{
    BASELINE_SCHEMA_VERSION, BUSY_TIMEOUT, COORDINATOR_LOCK_RETRY_INTERVAL, COORDINATOR_LOCK_WAIT,
    CURRENT_SCHEMA_VERSION, HULL_APPLICATION_ID, SQLITE_MIN_VERSION, SeatId, Store, StoreError,
    StoreInner, parse_id,
};
use rusqlite::{Connection, Transaction, TransactionBehavior};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod accounts;

#[derive(Debug)]
pub enum PersistenceError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    Serialization(serde_json::Error),
    Poisoned,
    MalformedRecord,
    MigrationForeignKeyViolation,
    ProviderSettingsInvalid,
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
            Self::ProviderSettingsInvalid => {
                "provider-routes.json is not valid JSON. Fix or remove it, then open Hull again."
            }
            Self::MigrationForeignKeyViolation => {
                "Hull could not upgrade its local data because it contains invalid references."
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
            Self::Poisoned
            | Self::MalformedRecord
            | Self::MigrationForeignKeyViolation
            | Self::ProviderSettingsInvalid => None,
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
            let upgraded = initialize_schema(&mut connection, path)?;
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
            crate::pending_messages::release_held_progress(&transaction, hull_seat)?;
            transaction.commit()?;
            // Only now is the upgraded database known to open, so older copies can go.
            if upgraded && let Err(error) = remove_old_upgrade_backups(path) {
                tracing::warn!(%error, "could not remove old database backups");
            }
            Ok(hull_seat)
        })();
        let hull_seat = result.map_err(|source| match moved_aside_as.as_ref() {
            Some(backup) => StoreError::Open(crate::StoreOpenError::DataReset {
                backup: backup.clone(),
                source: Box::new(source),
            }),
            None => source,
        })?;
        Ok(Self {
            inner: Arc::new(StoreInner {
                hull_seat,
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

/// Copies taken before schema upgrades that are kept; each is the size of the database.
const KEPT_UPGRADE_BACKUPS: usize = 3;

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
    let is_hull = application_id == HULL_APPLICATION_ID;
    if is_hull && schema_version > CURRENT_SCHEMA_VERSION {
        return Err(StoreError::Open(crate::StoreOpenError::NewerData {
            found: schema_version,
        }));
    }
    if is_empty
        || (is_hull && (BASELINE_SCHEMA_VERSION..=CURRENT_SCHEMA_VERSION).contains(&schema_version))
    {
        let backups = database_backups(path)?;
        let preserved = (!backups.is_empty()).then(|| backups.join(", "));
        return Ok((connection, preserved));
    }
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

/// Upgrade steps in order. Step `n` moves the schema from `BASELINE_SCHEMA_VERSION + n` to the
/// next version. Every schema change appends a step here and updates `current_schema.sql`.
pub(crate) const MIGRATIONS: &[&str] = &[
    "ALTER TABLE pending_messages ADD COLUMN from_name TEXT",
    // Answers to a routine's question could not start their turn, so their wakes were retried and
    // stopped. Start them over, before the next step reads them as live.
    "UPDATE wake_intents SET attempts=0,next_attempt_at=NULL,last_failure=NULL,stop_reason=NULL,revision=revision+1
     WHERE state='pending' AND decision_id IS NOT NULL AND attempts>0 AND last_failure='transient'
         AND task_id IN (SELECT id FROM tasks WHERE state='pending')
         AND task_id IN (SELECT json_extract(occurrence_json,'$.task') FROM routine_occurrences)",
    // Closes tasks that stayed pending after their work ended. `runs::close_ended_task` now does
    // this as runs end.
    "UPDATE tasks SET revision=revision+1,
         state=CASE (SELECT state FROM runs WHERE task_id=tasks.id ORDER BY started_at DESC,rowid DESC LIMIT 1)
             WHEN 'completed' THEN 'completed' ELSE 'cancelled' END
     WHERE state='pending' AND blocked_reason IS NULL
         AND CASE (SELECT state FROM runs WHERE task_id=tasks.id ORDER BY started_at DESC,rowid DESC LIMIT 1)
             WHEN 'cancelled' THEN 1 WHEN 'running' THEN 0
             ELSE reply_message_id IS NOT NULL OR requester_seat=owner END
         AND EXISTS(SELECT 1 FROM runs WHERE task_id=tasks.id)
         AND NOT EXISTS(SELECT 1 FROM pending_messages WHERE task_id=tasks.id AND claimed_run IS NULL)
         AND NOT EXISTS(SELECT 1 FROM wake_intents WHERE task_id=tasks.id AND state='pending' AND stop_reason IS NULL)
         AND NOT EXISTS(SELECT 1 FROM decisions JOIN runs ON runs.id=source_run_id
             WHERE runs.task_id=tasks.id AND decisions.state='open')",
    "CREATE TABLE chat_resets(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    seat_id TEXT NOT NULL REFERENCES seats(id) ON DELETE CASCADE,
    requested_by TEXT NOT NULL,
    requester_name TEXT NOT NULL,
    reason TEXT NOT NULL,
    requested_at TEXT NOT NULL,
    -- Set when the request takes effect: the run that started fresh, where the seat's context now
    -- begins, and where the chat the user sees still begins.
    first_run TEXT,
    context_start INTEGER,
    shown_from INTEGER
);
CREATE INDEX chat_resets_by_seat ON chat_resets(seat_id,id);",
    "ALTER TABLE tasks ADD COLUMN outcome_audience TEXT CHECK(outcome_audience IN ('user','team'))",
    "ALTER TABLE tasks ADD COLUMN revision_root TEXT REFERENCES tasks(id)",
    // Message JSON and work outcomes now carry optional originating path context.
    "ALTER TABLE tasks ADD COLUMN outcome_path_context TEXT",
    "ALTER TABLE pending_messages ADD COLUMN is_notice INTEGER NOT NULL DEFAULT 0 CHECK(is_notice IN (0,1))",
    "ALTER TABLE tasks ADD COLUMN needs_no_answer INTEGER NOT NULL DEFAULT 0 CHECK(needs_no_answer IN (0,1))",
    // Shell completions are durable wakes too. Unlike decision continuations, their source is a
    // command, so retain its unique id and permit project-chat and host routes without a decision.
    "ALTER TABLE wake_intents RENAME TO wake_intents_before_shell_wakes;
CREATE TABLE wake_intents(
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id),
    task_id TEXT REFERENCES tasks(id),
    target_seat TEXT NOT NULL,
    decision_id TEXT REFERENCES decisions(decision_id),
    source_run_id TEXT REFERENCES runs(id),
    delivered_run_id TEXT UNIQUE REFERENCES runs(id),
    state TEXT NOT NULL CHECK(state IN ('pending','delivered')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    last_failure TEXT CHECK(last_failure IS NULL OR last_failure IN ('transient','target_unavailable','stale_owner','cancelled')),
    revision INTEGER NOT NULL DEFAULT 0 CHECK(revision >= 0),
    stop_reason TEXT CHECK(stop_reason IS NULL OR stop_reason IN ('attempts_exhausted','source_interrupted')),
    continuation_context TEXT,
    shell_task_id TEXT UNIQUE,
    CHECK((project_id IS NOT NULL AND task_id IS NOT NULL) OR (task_id IS NULL AND decision_id IS NOT NULL AND source_run_id IS NOT NULL) OR (shell_task_id IS NOT NULL AND source_run_id IS NOT NULL))
);
INSERT INTO wake_intents(id,project_id,task_id,target_seat,decision_id,source_run_id,delivered_run_id,state,attempts,next_attempt_at,last_failure,revision,stop_reason,continuation_context)
 SELECT id,project_id,task_id,target_seat,decision_id,source_run_id,delivered_run_id,state,attempts,next_attempt_at,last_failure,revision,stop_reason,continuation_context FROM wake_intents_before_shell_wakes;
DROP TABLE wake_intents_before_shell_wakes;
CREATE UNIQUE INDEX wake_by_decision ON wake_intents(decision_id) WHERE decision_id IS NOT NULL;",
    // Delivered used to infer which unaccepted results the user wanted; keep each one it showed.
    "ALTER TABLE tasks ADD COLUMN delivery_requested INTEGER NOT NULL DEFAULT 0 CHECK(delivery_requested IN (0,1));
UPDATE tasks SET delivery_requested=1
 WHERE state='completed' AND outcome_revision IS NOT NULL AND accepted_at IS NULL
   AND outcome_audience IS NOT 'team'
   AND (EXISTS(SELECT 1 FROM tasks request
                WHERE request.id=tasks.origin_task AND request.project_id=tasks.project_id
                  AND request.owner=tasks.owner AND request.outcome_revision IS NULL
                  AND request.requester_seat='00000000-0000-4000-8000-000000000001')
        OR ((requester_seat IS NULL OR requester_seat='00000000-0000-4000-8000-000000000001'
             OR outcome_audience='user')
            AND NOT (reply_message_id IS NOT NULL
                     AND reply_message_id IS json_extract(input_json,'$[0].id'))))",
    "ALTER TABLE seats ADD COLUMN todo_source_task_id TEXT REFERENCES tasks(id);
ALTER TABLE seats ADD COLUMN todo_source_run_id TEXT REFERENCES runs(id);",
    // A work outcome may be described without a separate done condition. Rebuild the table to
    // remove the obsolete paired-null constraint while preserving all task records and indexes.
    "CREATE TABLE tasks_rebuilt(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL,
    accepted_at TEXT,
    delivery_requested INTEGER NOT NULL DEFAULT 0 CHECK(delivery_requested IN (0,1)),
    owner TEXT,
    requester_seat TEXT,
    requester_run TEXT REFERENCES runs(id),
    origin_task TEXT,
    revision_root TEXT REFERENCES tasks_rebuilt(id),
    reply_message_id TEXT,
    needs_no_answer INTEGER NOT NULL DEFAULT 0 CHECK(needs_no_answer IN (0,1)),
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','completed','cancelled')),
    blocked_reason TEXT,
    mission_id TEXT,
    slice_id TEXT,
    outcome TEXT,
    done_condition TEXT,
    source_revision_json TEXT,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    input_json TEXT,
    evidence_json TEXT NOT NULL DEFAULT '[]',
    outcome_revision INTEGER CHECK(outcome_revision IS NULL OR outcome_revision > 0),
    outcome_source_task_id TEXT REFERENCES tasks_rebuilt(id),
    outcome_result TEXT,
    outcome_path_context TEXT,
    outcome_actor_json TEXT,
    outcome_declared_at TEXT,
    outcome_audience TEXT CHECK(outcome_audience IN ('user','team')),
    cancellation_source_task_id TEXT REFERENCES tasks_rebuilt(id),
    cancellation_source_run_id TEXT REFERENCES runs(id),
    cancellation_source_attempt INTEGER CHECK(cancellation_source_attempt IS NULL OR cancellation_source_attempt > 0),
    cancellation_revision INTEGER CHECK(cancellation_revision IS NULL OR cancellation_revision > 0),
    cancellation_reason TEXT,
    cancellation_actor_json TEXT,
    cancellation_declared_at TEXT,
    FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id),
    FOREIGN KEY(project_id,mission_id,slice_id) REFERENCES slices(project_id,mission_id,id),
    CHECK(json_valid(evidence_json)),
    CHECK(outcome IS NULL OR input_json IS NOT NULL),
    CHECK((outcome_revision IS NULL AND outcome_source_task_id IS NULL AND outcome_result IS NULL AND outcome_actor_json IS NULL AND outcome_declared_at IS NULL ) OR (outcome_revision IS NOT NULL AND outcome_source_task_id IS NOT NULL AND outcome_result IS NOT NULL AND outcome_actor_json IS NOT NULL AND outcome_declared_at IS NOT NULL )),
    CHECK((cancellation_revision IS NULL AND cancellation_source_task_id IS NULL AND cancellation_source_run_id IS NULL AND cancellation_source_attempt IS NULL AND cancellation_reason IS NULL AND cancellation_actor_json IS NULL AND cancellation_declared_at IS NULL ) OR (cancellation_revision IS NOT NULL AND cancellation_source_task_id IS NOT NULL AND cancellation_source_run_id IS NOT NULL AND cancellation_source_attempt IS NOT NULL AND cancellation_reason IS NOT NULL AND cancellation_actor_json IS NOT NULL AND cancellation_declared_at IS NOT NULL ))
);
INSERT INTO tasks_rebuilt(
    id,project_id,title,accepted_at,delivery_requested,owner,requester_seat,requester_run,
    origin_task,revision_root,reply_message_id,needs_no_answer,state,blocked_reason,mission_id,
    slice_id,outcome,done_condition,source_revision_json,revision,input_json,evidence_json,
    outcome_revision,outcome_source_task_id,outcome_result,outcome_path_context,outcome_actor_json,
    outcome_declared_at,outcome_audience,cancellation_source_task_id,cancellation_source_run_id,
    cancellation_source_attempt,cancellation_revision,cancellation_reason,cancellation_actor_json,
    cancellation_declared_at
)
SELECT
    id,project_id,title,accepted_at,delivery_requested,owner,requester_seat,requester_run,
    origin_task,revision_root,reply_message_id,needs_no_answer,state,blocked_reason,mission_id,
    slice_id,outcome,done_condition,source_revision_json,revision,input_json,evidence_json,
    outcome_revision,outcome_source_task_id,outcome_result,outcome_path_context,outcome_actor_json,
    outcome_declared_at,outcome_audience,cancellation_source_task_id,cancellation_source_run_id,
    cancellation_source_attempt,cancellation_revision,cancellation_reason,cancellation_actor_json,
    cancellation_declared_at
FROM tasks;
DROP TABLE tasks;
ALTER TABLE tasks_rebuilt RENAME TO tasks;
CREATE INDEX tasks_by_requester_run ON tasks(requester_run,reply_message_id) WHERE requester_run IS NOT NULL;
CREATE INDEX tasks_by_project_owner_state ON tasks(project_id,owner,state,id);
CREATE INDEX tasks_by_project_id ON tasks(project_id,id);",
    // The task table already changed in this release, so remove these unused columns while
    // preserving every remaining task field in SQLite's native column-drop migration.
    "ALTER TABLE tasks DROP COLUMN source_revision_json;
ALTER TABLE tasks DROP COLUMN outcome_audience;",
    // Readers now use the stored delivery flag, so preserve visibility for descendants that
    // were created before task creation inherited it.
    "WITH RECURSIVE descendants(id) AS (
         SELECT child.id FROM tasks child JOIN tasks parent ON parent.id=child.origin_task
          WHERE parent.delivery_requested=1
         UNION
         SELECT child.id FROM tasks child JOIN descendants parent ON parent.id=child.origin_task
     )
     UPDATE tasks SET delivery_requested=1 WHERE id IN descendants",
    "ALTER TABLE wake_intents RENAME TO wake_intents_before_cancelled_stop_reason;
CREATE TABLE wake_intents(
    id TEXT PRIMARY KEY, project_id TEXT REFERENCES projects(id), task_id TEXT REFERENCES tasks(id),
    target_seat TEXT NOT NULL, decision_id TEXT REFERENCES decisions(decision_id),
    source_run_id TEXT REFERENCES runs(id), delivered_run_id TEXT UNIQUE REFERENCES runs(id),
    state TEXT NOT NULL CHECK(state IN ('pending','delivered')), attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    last_failure TEXT CHECK(last_failure IS NULL OR last_failure IN ('transient','target_unavailable','stale_owner','cancelled')),
    revision INTEGER NOT NULL DEFAULT 0 CHECK(revision >= 0),
    stop_reason TEXT CHECK(stop_reason IS NULL OR stop_reason IN ('attempts_exhausted','cancelled','source_interrupted')),
    continuation_context TEXT, shell_task_id TEXT UNIQUE,
    CHECK((project_id IS NOT NULL AND task_id IS NOT NULL) OR (task_id IS NULL AND decision_id IS NOT NULL AND source_run_id IS NOT NULL) OR (shell_task_id IS NOT NULL AND source_run_id IS NOT NULL))
);
INSERT INTO wake_intents SELECT * FROM wake_intents_before_cancelled_stop_reason;
DROP TABLE wake_intents_before_cancelled_stop_reason;
CREATE UNIQUE INDEX wake_by_decision ON wake_intents(decision_id) WHERE decision_id IS NOT NULL;
UPDATE wake_intents SET stop_reason='cancelled'
 WHERE stop_reason='attempts_exhausted' AND last_failure='cancelled';",
    "CREATE TABLE work_dismissals(
        scope_id TEXT NOT NULL,
        project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
        work_id TEXT NOT NULL,
        revision INTEGER NOT NULL CHECK(revision > 0),
        kind TEXT NOT NULL CHECK(kind IN ('inbox','delivered')),
        CHECK((scope_id = 'host' AND project_id IS NULL) OR (scope_id <> 'host' AND project_id IS NOT NULL)),
        PRIMARY KEY(scope_id,work_id,revision,kind)
    );",
    "CREATE TABLE composer_drafts(
        seat_id TEXT PRIMARY KEY REFERENCES seats(id) ON DELETE CASCADE,
        text TEXT NOT NULL,
        schedule INTEGER NOT NULL CHECK(schedule IN (0,1)),
        token_start INTEGER,
        token_end INTEGER,
        CHECK((token_start IS NULL) = (token_end IS NULL)),
        CHECK(token_start IS NULL OR (token_start >= 0 AND token_end >= token_start))
    );",
    // Mark the formerly prose-identified display-only instruction warnings so real system
    // instructions sharing their opening words remain model input.
    "UPDATE transcripts
     SET message_json=json_set(message_json,'$.diagnostic','instruction_warning')
     WHERE json_extract(message_json,'$.role')='system'
       AND json_extract(message_json,'$.content[0].type')='text'
       AND json_extract(message_json,'$.content[0].value.text') LIKE 'Hull instruction warning: % was truncated at the combined % instruction budget. Generation uses only the retained UTF-8 prefix. Shorten the instruction files to include omitted content.'",
    // cache_*_tokens store an omitted count as 0 so totals can sum them; reported_cache_* keep
    // NULL, so a context reading can say a count is unknown. A row with context_total is a
    // reading; context_reading_after is the last usage row from before the context changed.
    "ALTER TABLE usage ADD COLUMN reported_cache_read INTEGER CHECK(reported_cache_read IS NULL OR reported_cache_read >= 0);
ALTER TABLE usage ADD COLUMN reported_cache_write INTEGER CHECK(reported_cache_write IS NULL OR reported_cache_write >= 0);
ALTER TABLE usage ADD COLUMN context_total INTEGER CHECK(context_total IS NULL OR context_total >= 0);
CREATE INDEX usage_context_readings ON usage(seat_id,id) WHERE context_total IS NOT NULL;
ALTER TABLE seats ADD COLUMN context_reading_after INTEGER NOT NULL DEFAULT 0;",
    // Finding a task's runs, and paging chat history newest first, must not scan the history.
    "CREATE INDEX runs_by_task_seat ON runs(task_id,seat_id);
CREATE INDEX runs_by_started_at ON runs(started_at);
CREATE INDEX transcripts_by_created_at ON transcripts(created_at);",
    // Unread replies: the sidebar's dot and the finished-work notification read them.
    "ALTER TABLE runs ADD COLUMN user_joined INTEGER NOT NULL DEFAULT 0 CHECK(user_joined IN (0,1));
ALTER TABLE seats ADD COLUMN unread_reply TEXT CHECK(unread_reply IN ('reply','failed'));",
    // The seat a question only matters for, so removing that seat takes the question with it.
    "ALTER TABLE decisions ADD COLUMN about_seat_id TEXT",
    // A seat saves its account and model instead of naming a per-model route. A seat with no
    // chosen effort ran at its route's, so that is written down. A route the file no longer has
    // keeps its name as the account, which shows as a removed connection.
    "CREATE TEMP TABLE IF NOT EXISTS saved_routes(id TEXT PRIMARY KEY, account TEXT NOT NULL, model TEXT NOT NULL, effort TEXT);
UPDATE seats SET model_route_current_json=(
    SELECT json_object('account',COALESCE(saved.account,old.id),'model',COALESCE(saved.model,''),
        'effort',COALESCE(json_extract(seats.model_route_current_json,'$.effort'),saved.effort),
        'speed',json_extract(seats.model_route_current_json,'$.speed'))
    FROM (SELECT json_extract(seats.model_route_current_json,'$.route_id') AS id) AS old
    LEFT JOIN temp.saved_routes AS saved ON saved.id=old.id)
 WHERE json_extract(model_route_current_json,'$.route_id') IS NOT NULL;
UPDATE runs SET route_id=(SELECT account FROM temp.saved_routes AS saved WHERE saved.id=runs.route_id)
 WHERE route_id IN (SELECT id FROM temp.saved_routes);
DROP TABLE temp.saved_routes;",
    // Hull no longer reads `.hull/project.json`, the only writer of this table.
    "DROP TABLE portable_definition_sources",
    // Nothing but a hand-written team file could create a slice. A column named in a constraint
    // cannot be dropped, so both tables are rebuilt.
    "CREATE TABLE decisions_rebuilt(
    project_id TEXT REFERENCES projects(id),
    decision_id TEXT PRIMARY KEY,
    requester_seat_id TEXT NOT NULL REFERENCES seats(id),
    source_run_id TEXT REFERENCES runs(id),
    source_attempt INTEGER CHECK(source_attempt IS NULL OR source_attempt > 0),
    source_message_id TEXT,
    source_call_id TEXT,
    urgency TEXT NOT NULL CHECK(urgency IN ('urgent','normal')),
    created_at TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('open','answered','cancelled')),
    revision INTEGER NOT NULL CHECK(revision > 0),
    mission_id TEXT,
    origin_task_id TEXT,
    blocked_json TEXT NOT NULL CHECK(json_valid(blocked_json)),
    question_kind TEXT NOT NULL,
    question TEXT NOT NULL,
    response_options_json TEXT NOT NULL CHECK(json_valid(response_options_json)),
    evidence_json TEXT NOT NULL CHECK(json_valid(evidence_json)),
    proposal_json TEXT CHECK(proposal_json IS NULL OR json_valid(proposal_json)),
    review_links_json TEXT NOT NULL CHECK(json_valid(review_links_json)),
    blocker_task_id TEXT,
    blocker_owner_id TEXT,
    away_triage_json TEXT CHECK(away_triage_json IS NULL OR json_valid(away_triage_json)),
    ambiguous_triage_json TEXT NOT NULL CHECK(json_valid(ambiguous_triage_json)),
    answer_command_json TEXT CHECK(answer_command_json IS NULL OR json_valid(answer_command_json)),
    about_seat_id TEXT,
    CHECK((blocker_task_id IS NULL)=(blocker_owner_id IS NULL)),
    CHECK(project_id IS NOT NULL OR mission_id IS NULL),
    FOREIGN KEY(source_run_id,source_message_id) REFERENCES transcripts(run_id,message_id),
    CHECK((source_run_id IS NULL AND source_attempt IS NULL AND source_message_id IS NULL AND source_call_id IS NULL)
       OR (source_run_id IS NOT NULL AND source_attempt IS NOT NULL AND ((source_message_id IS NULL AND source_call_id IS NULL) OR (source_message_id IS NOT NULL AND source_call_id IS NOT NULL))))
);
INSERT INTO decisions_rebuilt(project_id,decision_id,requester_seat_id,source_run_id,source_attempt,source_message_id,source_call_id,urgency,created_at,state,revision,mission_id,origin_task_id,blocked_json,question_kind,question,response_options_json,evidence_json,proposal_json,review_links_json,blocker_task_id,blocker_owner_id,away_triage_json,ambiguous_triage_json,answer_command_json,about_seat_id)
 SELECT project_id,decision_id,requester_seat_id,source_run_id,source_attempt,source_message_id,source_call_id,urgency,created_at,state,revision,mission_id,origin_task_id,blocked_json,question_kind,question,response_options_json,evidence_json,proposal_json,review_links_json,blocker_task_id,blocker_owner_id,away_triage_json,ambiguous_triage_json,answer_command_json,about_seat_id FROM decisions;
DROP TABLE decisions;
ALTER TABLE decisions_rebuilt RENAME TO decisions;
CREATE UNIQUE INDEX decisions_by_source_call ON decisions(source_run_id,source_call_id) WHERE source_call_id IS NOT NULL;
CREATE INDEX decisions_by_inbox ON decisions(project_id,state,urgency,created_at,decision_id);
CREATE INDEX decisions_by_project_state ON decisions(project_id,state,created_at,decision_id);
CREATE TABLE tasks_rebuilt(
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id),
    title TEXT NOT NULL,
    accepted_at TEXT,
    delivery_requested INTEGER NOT NULL DEFAULT 0 CHECK(delivery_requested IN (0,1)),
    owner TEXT,
    requester_seat TEXT,
    requester_run TEXT REFERENCES runs(id),
    origin_task TEXT,
    revision_root TEXT REFERENCES tasks_rebuilt(id),
    reply_message_id TEXT,
    needs_no_answer INTEGER NOT NULL DEFAULT 0 CHECK(needs_no_answer IN (0,1)),
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','completed','cancelled')),
    blocked_reason TEXT,
    mission_id TEXT,
    outcome TEXT,
    done_condition TEXT,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    input_json TEXT,
    evidence_json TEXT NOT NULL DEFAULT '[]',
    outcome_revision INTEGER CHECK(outcome_revision IS NULL OR outcome_revision > 0),
    outcome_source_task_id TEXT REFERENCES tasks_rebuilt(id),
    outcome_result TEXT,
    outcome_path_context TEXT,
    outcome_actor_json TEXT,
    outcome_declared_at TEXT,
    cancellation_source_task_id TEXT REFERENCES tasks_rebuilt(id),
    cancellation_source_run_id TEXT REFERENCES runs(id),
    cancellation_source_attempt INTEGER CHECK(cancellation_source_attempt IS NULL OR cancellation_source_attempt > 0),
    cancellation_revision INTEGER CHECK(cancellation_revision IS NULL OR cancellation_revision > 0),
    cancellation_reason TEXT,
    cancellation_actor_json TEXT,
    cancellation_declared_at TEXT,
    FOREIGN KEY(project_id,mission_id) REFERENCES missions(project_id,id),
    CHECK(json_valid(evidence_json)),
    CHECK(outcome IS NULL OR input_json IS NOT NULL),
    CHECK((outcome_revision IS NULL AND outcome_source_task_id IS NULL AND outcome_result IS NULL AND outcome_actor_json IS NULL AND outcome_declared_at IS NULL ) OR (outcome_revision IS NOT NULL AND outcome_source_task_id IS NOT NULL AND outcome_result IS NOT NULL AND outcome_actor_json IS NOT NULL AND outcome_declared_at IS NOT NULL )),
    CHECK((cancellation_revision IS NULL AND cancellation_source_task_id IS NULL AND cancellation_source_run_id IS NULL AND cancellation_source_attempt IS NULL AND cancellation_reason IS NULL AND cancellation_actor_json IS NULL AND cancellation_declared_at IS NULL ) OR (cancellation_revision IS NOT NULL AND cancellation_source_task_id IS NOT NULL AND cancellation_source_run_id IS NOT NULL AND cancellation_source_attempt IS NOT NULL AND cancellation_reason IS NOT NULL AND cancellation_actor_json IS NOT NULL AND cancellation_declared_at IS NOT NULL ))
);
INSERT INTO tasks_rebuilt(id,project_id,title,accepted_at,delivery_requested,owner,requester_seat,requester_run,origin_task,revision_root,reply_message_id,needs_no_answer,state,blocked_reason,mission_id,outcome,done_condition,revision,input_json,evidence_json,outcome_revision,outcome_source_task_id,outcome_result,outcome_path_context,outcome_actor_json,outcome_declared_at,cancellation_source_task_id,cancellation_source_run_id,cancellation_source_attempt,cancellation_revision,cancellation_reason,cancellation_actor_json,cancellation_declared_at)
 SELECT id,project_id,title,accepted_at,delivery_requested,owner,requester_seat,requester_run,origin_task,revision_root,reply_message_id,needs_no_answer,state,blocked_reason,mission_id,outcome,done_condition,revision,input_json,evidence_json,outcome_revision,outcome_source_task_id,outcome_result,outcome_path_context,outcome_actor_json,outcome_declared_at,cancellation_source_task_id,cancellation_source_run_id,cancellation_source_attempt,cancellation_revision,cancellation_reason,cancellation_actor_json,cancellation_declared_at FROM tasks;
DROP TABLE tasks;
ALTER TABLE tasks_rebuilt RENAME TO tasks;
CREATE INDEX tasks_by_requester_run ON tasks(requester_run,reply_message_id) WHERE requester_run IS NOT NULL;
CREATE INDEX tasks_by_project_owner_state ON tasks(project_id,owner,state,id);
CREATE INDEX tasks_by_project_id ON tasks(project_id,id);
DROP TABLE slices;",
    // Each request between seats is one record: its parent work, status and answer. Only an answer
    // the previous build would still send at launch is kept as owed, so the upgrade neither loses
    // one nor sends or wakes anything that build would not have.
    "ALTER TABLE tasks ADD COLUMN parent TEXT;
ALTER TABLE tasks ADD COLUMN status TEXT CHECK(status IN ('waiting','working','answered','failed','stopped'));
ALTER TABLE tasks ADD COLUMN reply TEXT;
CREATE TEMP TABLE owing AS SELECT id FROM tasks WHERE requester_seat IS NOT NULL AND requester_seat<>owner
    AND needs_no_answer=0 AND outcome IS NOT NULL;
UPDATE tasks SET parent=COALESCE(
    (SELECT origin.id FROM tasks origin WHERE origin.id=tasks.origin_task AND origin.owner=tasks.requester_seat),
    (SELECT sending.id FROM runs source JOIN tasks sending ON sending.id=source.task_id
        WHERE source.id=tasks.requester_run AND source.seat_id=tasks.requester_seat
            AND NOT (sending.reply_message_id IS NULL AND sending.id IN (SELECT id FROM owing))))
    WHERE requester_seat IS NOT NULL;
UPDATE tasks SET parent=NULL WHERE parent IN (SELECT sent_to.id FROM tasks sent_to WHERE sent_to.requester_seat=tasks.owner);
UPDATE tasks SET status=CASE WHEN reply_message_id IS NOT NULL THEN 'answered'
        WHEN state='pending' THEN 'waiting' WHEN state='cancelled' THEN 'stopped' ELSE 'answered' END
    WHERE id IN (SELECT id FROM owing);
CREATE INDEX tasks_by_parent ON tasks(parent) WHERE parent IS NOT NULL;
CREATE INDEX tasks_by_owner_working ON tasks(owner) WHERE status='working';
CREATE INDEX tasks_by_owed_reply ON tasks(status) WHERE reply IS NOT NULL AND reply_message_id IS NULL;
CREATE TEMP TABLE unsent AS
    SELECT request.id AS request, run.id AS run, run.state AS state, run.error AS error,
        run.task_id AS task
    FROM runs run JOIN tasks task ON task.id=run.task_id
    LEFT JOIN tasks origin ON origin.id=task.origin_task
    JOIN tasks request ON request.id=CASE
        WHEN origin.owner=run.seat_id THEN origin.id WHEN task.owner=run.seat_id THEN task.id END
    WHERE run.state IN ('completed','failed') AND run.rewound=0
        AND run.rowid=(SELECT latest.rowid FROM runs latest WHERE latest.task_id=run.task_id
            AND latest.seat_id=run.seat_id ORDER BY latest.started_at DESC, latest.rowid DESC LIMIT 1)
        AND request.id IN (SELECT id FROM owing) AND request.reply_message_id IS NULL
    UNION ALL
    SELECT request.id, run.id, run.state, run.error, joined.id
    FROM runs run
    CROSS JOIN tasks joined ON joined.project_id=run.project_id AND joined.owner=run.seat_id
    LEFT JOIN tasks origin ON origin.id=joined.origin_task
    CROSS JOIN tasks request ON request.id=CASE
        WHEN origin.owner=run.seat_id THEN origin.id ELSE joined.id END
    CROSS JOIN transcripts ON transcripts.run_id=run.id AND message_id IN (
        SELECT json_extract(joined.input_json,'$[0].id')
        UNION ALL SELECT sent.reply_message_id FROM tasks sent JOIN runs source ON source.id=sent.requester_run
            LEFT JOIN tasks passed ON passed.id=sent.origin_task
            WHERE sent.requester_seat=run.seat_id
                AND joined.id=CASE WHEN passed.owner=run.seat_id THEN passed.id ELSE source.task_id END)
    WHERE run.rowid IN (SELECT MAX(rowid) FROM runs GROUP BY seat_id
            UNION SELECT read.rowid FROM tasks held
                JOIN transcripts input ON input.message_id=json_extract(held.input_json,'$[0].id')
                JOIN runs read ON read.id=input.run_id
                WHERE held.state='pending')
        AND run.state='completed' AND run.rewound=0
        AND CASE joined.state
            WHEN 'completed' THEN run.rowid=(SELECT MAX(rowid) FROM runs WHERE seat_id=run.seat_id)
            WHEN 'pending' THEN NOT EXISTS(SELECT 1 FROM runs WHERE task_id=joined.id)
                AND NOT EXISTS(SELECT 1 FROM pending_messages WHERE task_id=joined.id)
                AND run.rowid=(SELECT MAX(held.rowid) FROM transcripts read
                    JOIN runs held ON held.id=read.run_id
                    WHERE read.message_id=json_extract(joined.input_json,'$[0].id')
                        AND held.seat_id=run.seat_id)
        END
        AND request.id IN (SELECT id FROM owing) AND request.reply_message_id IS NULL
        AND joined.id<>run.task_id;
-- A failed turn's change that no turn has read yet is answered by the turn that reads it.
DELETE FROM unsent WHERE state='failed' AND EXISTS(
    SELECT 1 FROM tasks JOIN pending_messages held ON held.task_id=tasks.id
    WHERE tasks.id=unsent.task AND held.claimed_run IS NULL AND held.from_seat=tasks.requester_seat
        AND held.id IS NOT json_extract(tasks.input_json,'$[0].id'));
-- A finished turn that asked the user, or whose work passed on or command was still out, sends
-- nothing.
DELETE FROM unsent WHERE state='completed' AND (
    EXISTS(SELECT 1 FROM decisions WHERE source_run_id=unsent.run AND state<>'cancelled')
    OR EXISTS(SELECT 1 FROM runs run JOIN tasks task ON task.id=unsent.task
        LEFT JOIN tasks origin ON origin.id=task.origin_task AND origin.owner=run.seat_id
        JOIN tasks request ON request.id=COALESCE(origin.id,task.id)
        JOIN tasks sent ON sent.requester_seat=run.seat_id
        LEFT JOIN runs source ON source.id=sent.requester_run
        LEFT JOIN tasks sending ON sending.id=source.task_id
            AND NOT (sending.reply_message_id IS NULL AND sending.id IN (SELECT id FROM owing))
        WHERE run.id=unsent.run AND COALESCE(sent.origin_task,sending.id)=request.id
            AND sent.needs_no_answer=0 AND sent.owner IS NOT request.requester_seat
            AND (sent.owner<>run.seat_id OR (sent.state='pending' AND sent.id<>run.task_id))
            AND (sent.state<>'cancelled' OR sent.reply_message_id IS NOT NULL)
            AND (sent.reply_message_id IS NULL
                OR EXISTS(SELECT 1 FROM pending_messages
                    WHERE id=sent.reply_message_id AND claimed_run IS NOT unsent.run)
                OR EXISTS(SELECT 1 FROM transcripts JOIN runs later ON later.id=run_id
                    WHERE message_id=sent.reply_message_id AND later.rowid>run.rowid)))
    OR EXISTS(SELECT 1 FROM wake_intents wake JOIN runs run ON run.id=wake.source_run_id
        WHERE wake.source_run_id=unsent.run AND wake.shell_task_id IS NOT NULL
            AND wake.stop_reason IS NULL
            AND NOT (run.state<>'failed' AND EXISTS(SELECT 1 FROM transcripts
                WHERE message_id=wake.id AND run_id=wake.source_run_id))
            AND (wake.task_id=unsent.task OR wake.task_id IS NULL
                AND run.source_task_id IS NULL AND run.task_id=unsent.task))
    OR EXISTS(SELECT 1 FROM wake_intents WHERE task_id=unsent.task AND source_run_id<>unsent.run
        AND shell_task_id IS NOT NULL AND state='pending' AND stop_reason IS NULL)
    OR EXISTS(SELECT 1 FROM tasks JOIN pending_messages held ON held.task_id=tasks.id
        WHERE tasks.id=unsent.task AND held.claimed_run IS NULL
            AND held.from_seat=tasks.requester_seat
            AND held.id IS NOT json_extract(tasks.input_json,'$[0].id')));
UPDATE tasks SET reply=(SELECT CASE unsent.state
        WHEN 'failed' THEN 'The work failed before it finished: ' || rtrim(COALESCE(unsent.error,'no reason was recorded'),'.')
            || '. Its completed actions are kept and it will not retry by itself.'
        ELSE COALESCE(
            (SELECT 'I withdrew the question this work was waiting on: '
                    || json_extract(summary_json,'$.reason')
                FROM activity JOIN decisions ON decision_id=ref_id JOIN runs ON runs.id=source_run_id
                WHERE runs.id=unsent.run AND kind='decision_cancelled' AND at>=ended_at
                ORDER BY activity.id DESC LIMIT 1),
            (SELECT text FROM run_final_replies WHERE run_id=unsent.run),
            (SELECT outcome_result FROM tasks own WHERE own.id=unsent.task)) END
        FROM unsent WHERE unsent.request=tasks.id LIMIT 1)
    WHERE id IN (SELECT request FROM unsent);
UPDATE tasks SET status=CASE (SELECT state FROM unsent WHERE unsent.request=tasks.id LIMIT 1)
        WHEN 'failed' THEN 'failed' ELSE 'answered' END
    WHERE reply IS NOT NULL;
-- Nothing will continue the other waiting requests, and the previous build left them unanswered.
WITH RECURSIVE live(id) AS (
    SELECT id FROM tasks WHERE status='waiting' AND (
        EXISTS(SELECT 1 FROM pending_messages WHERE task_id=tasks.id)
        OR EXISTS(SELECT 1 FROM runs WHERE task_id=tasks.id AND state='running')
        OR EXISTS(SELECT 1 FROM wake_intents WHERE task_id=tasks.id AND state='pending' AND stop_reason IS NULL)
        OR EXISTS(SELECT 1 FROM decisions JOIN runs ON runs.id=source_run_id
            WHERE runs.task_id=tasks.id AND decisions.state='open'))
    UNION SELECT parent FROM tasks
        WHERE parent IS NOT NULL AND reply IS NOT NULL AND reply_message_id IS NULL
    UNION SELECT tasks.parent FROM tasks JOIN live ON live.id=tasks.id WHERE tasks.parent IS NOT NULL)
UPDATE tasks SET status='stopped' WHERE status='waiting' AND id NOT IN (SELECT id FROM live);
DROP TABLE unsent;
DROP TABLE owing;
DROP INDEX tasks_by_requester_run;
ALTER TABLE tasks DROP COLUMN origin_task;
ALTER TABLE tasks DROP COLUMN needs_no_answer;
CREATE TRIGGER waiting_request_stops_with_its_work AFTER UPDATE OF state ON tasks
    WHEN NEW.state='cancelled' AND NEW.status='waiting'
BEGIN
    UPDATE tasks SET status='stopped' WHERE id=NEW.id;
END;",
    // What a run continued, and the answer that started it, move from its wake onto the run.
    "ALTER TABLE runs ADD COLUMN continues_run TEXT REFERENCES runs(id);
ALTER TABLE runs ADD COLUMN answer_context TEXT;
UPDATE runs SET continues_run=wake.source_run_id,
    answer_context=CASE WHEN wake.decision_id IS NOT NULL THEN wake.continuation_context END
    FROM wake_intents wake WHERE wake.delivered_run_id=runs.id;",
    // Command results and answers are queued messages. A command has its own record.
    "CREATE TABLE commands(
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL REFERENCES runs(id),
    task_id TEXT REFERENCES tasks(id),
    running INTEGER NOT NULL DEFAULT 1 CHECK(running IN (0,1)),
    result TEXT,
    message_id TEXT
);
CREATE INDEX commands_running ON commands(task_id) WHERE running;
CREATE INDEX commands_by_run ON commands(run_id);
ALTER TABLE pending_messages ADD COLUMN context TEXT;
ALTER TABLE pending_messages ADD COLUMN continues_run TEXT REFERENCES runs(id);
ALTER TABLE pending_messages ADD COLUMN decision_id TEXT;
ALTER TABLE decisions ADD COLUMN continuation_stop TEXT CHECK(continuation_stop IS NULL OR continuation_stop IN ('attempts_exhausted','cancelled','source_interrupted'));
UPDATE decisions SET continuation_stop=wake.stop_reason
    FROM wake_intents wake WHERE wake.decision_id=decisions.decision_id;
INSERT INTO commands(id,run_id,task_id,running,result)
    SELECT shell_task_id,source_run_id,task_id,
        state='pending' AND stop_reason IS NULL AND continuation_context IS NULL,continuation_context
    FROM wake_intents WHERE shell_task_id IS NOT NULL ORDER BY rowid;
-- A Hull chat continuation of a stopped turn was never delivered; its question says so.
UPDATE decisions SET continuation_stop='source_interrupted'
    WHERE decision_id IN (SELECT wake.decision_id FROM wake_intents wake
        JOIN runs ON runs.id=wake.source_run_id
        WHERE wake.state='pending' AND wake.stop_reason IS NULL AND wake.task_id IS NULL
            AND runs.state IN ('cancelled','interrupted'));
INSERT INTO pending_messages(id,seat_id,task_id,from_seat,from_name,text,created_at,context,continues_run,decision_id)
    SELECT wake.id,seats.id,COALESCE(wake.task_id,source.task_id),seats.id,seats.name,'',
        strftime('%Y-%m-%dT%H:%M:%fZ','now'),wake.continuation_context,wake.source_run_id,wake.decision_id
    FROM wake_intents wake JOIN seats ON seats.id=wake.target_seat
        LEFT JOIN runs source ON source.id=wake.source_run_id
    WHERE wake.state='pending' AND wake.stop_reason IS NULL AND wake.continuation_context IS NOT NULL
        AND COALESCE(json_extract(wake.continuation_context,'$.kind'),'')<>'cancelled'
        AND NOT (wake.task_id IS NULL AND COALESCE(source.state,'') IN ('cancelled','interrupted'))
        -- A result its completed turn read is already in the chat.
        AND NOT (wake.shell_task_id IS NOT NULL AND COALESCE(source.state,'')='completed'
            AND EXISTS(SELECT 1 FROM transcripts WHERE message_id=wake.id AND run_id=wake.source_run_id))
    ORDER BY wake.rowid;
UPDATE commands SET message_id=(SELECT queued.id FROM pending_messages queued,
        json_each(queued.context,'$.results') entry
    WHERE queued.decision_id IS NULL AND queued.context IS NOT NULL
        AND json_extract(entry.value,'$.result.task_id')=commands.id LIMIT 1);
DELETE FROM wake_intents WHERE shell_task_id IS NOT NULL OR decision_id IS NOT NULL;",
    // A routine run waiting to start is a queued assignment.
    "INSERT INTO pending_messages(id,seat_id,task_id,from_seat,from_name,text,created_at,message_json,context)
    SELECT json_extract(tasks.input_json,'$[0].id'),seats.id,tasks.id,seats.id,seats.name,'',
        strftime('%Y-%m-%dT%H:%M:%fZ','now'),json_extract(tasks.input_json,'$[0]'),'{\"kind\":\"routine\"}'
    FROM wake_intents wake JOIN tasks ON tasks.id=wake.task_id JOIN seats ON seats.id=wake.target_seat
    WHERE wake.state='pending' AND wake.stop_reason IS NULL AND tasks.state='pending'
        AND json_extract(tasks.input_json,'$[0].id') IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM pending_messages WHERE task_id=tasks.id)
    ORDER BY wake.rowid;
DELETE FROM wake_intents WHERE state='pending' AND stop_reason IS NULL;",
    // Every delivery is a queued message now.
    "DROP INDEX routine_occurrences_by_wake;
DROP TABLE wake_intents;",
    // Outcome evidence was also kept row by row. `tasks.evidence_json` is the one record, so first
    // give it any reference only a row holds. `seats.max_rounds` had no reader. Triage rows an
    // earlier Hull superseded were only held back by a list on the decision, so they go with it.
    "UPDATE tasks SET evidence_json=(
    SELECT json_group_array(json(entry)) FROM (
        SELECT value AS entry, 0 AS source, key AS position FROM json_each(tasks.evidence_json)
        UNION ALL
        SELECT json_object('task',tasks.id,'artifact',json(held.artifact_json),
                'actor',json(COALESCE(tasks.outcome_actor_json,tasks.cancellation_actor_json)),
                'attached_at',COALESCE(tasks.outcome_declared_at,tasks.cancellation_declared_at)),
            1, held.ordinal
        FROM task_outcome_evidence held WHERE held.task_id=tasks.id
            AND NOT EXISTS(SELECT 1 FROM json_each(tasks.evidence_json) kept
                WHERE json_extract(kept.value,'$.artifact')=json(held.artifact_json))
        ORDER BY 2,3))
    WHERE EXISTS(SELECT 1 FROM task_outcome_evidence held WHERE held.task_id=tasks.id
        AND NOT EXISTS(SELECT 1 FROM json_each(tasks.evidence_json) kept
            WHERE json_extract(kept.value,'$.artifact')=json(held.artifact_json)));
DROP TABLE task_outcome_evidence;
ALTER TABLE seats DROP COLUMN max_rounds;
DELETE FROM pending_messages WHERE id IN (
    SELECT held.value FROM decisions, json_each(decisions.ambiguous_triage_json) held);
ALTER TABLE decisions DROP COLUMN ambiguous_triage_json;",
    // Earlier schedules were all unbounded or one-offs; none belong to an interval series.
    "UPDATE routines SET definition_json=json_set(definition_json,'$.runs_started',0);",
    // Keep absolute slots, revision keys and interval progress. Calendar routines used to
    // repeat every period forever; count only their scheduled admissions, never Run now.
    "UPDATE routines SET definition_json=json_remove(json_set(definition_json,
        '$.recurrence.schedule.minutes',60*json_extract(definition_json,'$.recurrence.schedule.hours')),
        '$.recurrence.schedule.hours') WHERE json_extract(definition_json,'$.recurrence.kind')='interval';
    UPDATE routines SET definition_json=json_set(definition_json,
        '$.recurrence.schedule.repeat',json_object('every',1,'anchor',
            coalesce(substr(json_extract(definition_json,'$.next_due.nominal.key.local'),1,10),date('now')),'limit','never'),
        '$.runs_started',(SELECT count(*) FROM routine_occurrences o
        WHERE o.project_id=routines.project_id AND o.routine_id=routines.routine_id AND o.command_id LIKE 'scheduled:%'))
    WHERE json_extract(definition_json,'$.recurrence.kind') IN ('daily','weekly','monthly');",
];

/// Creates the schema or upgrades it; `true` when an existing database was upgraded.
fn initialize_schema(connection: &mut Connection, path: &Path) -> Result<bool, StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    // A later schema migration must also finish this older two-file migration first.
    if version >= accounts::VERSION {
        accounts::retry_pending(connection, path)?;
    }
    if version == CURRENT_SCHEMA_VERSION {
        return Ok(false);
    }
    if version >= BASELINE_SCHEMA_VERSION {
        // Read first: an unreadable routes file must not leave a database copy per launch.
        let accounts = if version < accounts::VERSION {
            accounts::load(connection, path)?
        } else {
            None
        };
        if let Some(accounts) = &accounts {
            accounts.mark_pending()?;
        }
        backup_before_migration(connection, path, version)?;
        migrate(connection, MIGRATIONS, version)?;
        if let Some(accounts) = accounts {
            accounts.save()?;
        }
        return Ok(true);
    }

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(include_str!("current_schema.sql"))?;
    provision_hull_lead(&transaction)?;
    transaction.pragma_update(None, "application_id", HULL_APPLICATION_ID)?;
    transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(false)
}

/// Applies each step after `version` in its own transaction and bumps `user_version` with it.
fn migrate(connection: &mut Connection, steps: &[&str], version: i64) -> Result<(), StoreError> {
    let first = usize::try_from(version - BASELINE_SCHEMA_VERSION).unwrap_or(steps.len());
    for (index, sql) in steps.iter().enumerate().skip(first) {
        connection.pragma_update(None, "foreign_keys", false)?;
        let result = (|| -> Result<(), StoreError> {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
            transaction.execute_batch(sql)?;
            let has_violation: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |row| row.get(0),
            )?;
            if has_violation {
                return Err(StoreError::Persistence(
                    PersistenceError::MigrationForeignKeyViolation,
                ));
            }
            let next = BASELINE_SCHEMA_VERSION + index as i64 + 1;
            transaction.pragma_update(None, "user_version", next)?;
            transaction.commit()?;
            Ok(())
        })();
        connection.pragma_update(None, "foreign_keys", true)?;
        result?;
    }
    Ok(())
}

/// A retry must leave the previous backup intact, even if the new copy fails.
fn backup_before_migration(
    connection: &Connection,
    path: &Path,
    version: i64,
) -> Result<(), StoreError> {
    let path = path.to_str().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid database path")
    })?;
    let mut backup = format!("{path}.pre-v{version}.bak");
    let reserved = match reserve_migration_backup(&backup) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let now = jiff::Timestamp::now().as_nanosecond();
            backup = format!("{path}.pre-v{version}.{now}.bak");
            reserve_migration_backup(&backup)?
        }
        Err(error) => return Err(error.into()),
    };
    let result = connection.execute("VACUUM INTO ?1", [&backup]);
    drop(reserved);
    if let Err(error) = result {
        if let Err(cleanup) = std::fs::remove_file(&backup) {
            tracing::warn!(%cleanup, "could not remove incomplete migration backup");
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(unix)]
fn reserve_migration_backup(path: &str) -> std::io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
fn reserve_migration_backup(path: &str) -> std::io::Result<File> {
    use std::{
        io,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Security::{
            ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce, GetLengthSid,
            GetTokenInformation, InitializeAcl, InitializeSecurityDescriptor, SE_DACL_PROTECTED,
            SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorControl,
            SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        Storage::FileSystem::{
            CREATE_NEW, CreateFileW, FILE_ALL_ACCESS, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ,
            FILE_SHARE_WRITE,
        },
        System::{
            SystemServices::SECURITY_DESCRIPTOR_REVISION,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    };

    let mut token = ptr::null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle and OpenProcessToken owns its output.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcessToken succeeded and ownership is transferred once.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    // SAFETY: a null buffer with length zero queries the required buffer size.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut size,
        )
    };
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
        return Err(error);
    }
    let mut user = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    // SAFETY: user has at least size writable bytes and TOKEN_USER's alignment.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            user.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: GetTokenInformation filled the buffer with TOKEN_USER and the SID it points to.
    let sid = unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    // SAFETY: the SID remains live in the token information buffer.
    let sid_size = unsafe { GetLengthSid(sid) } as usize;
    let acl_size = size_of::<ACL>() + std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart) + sid_size;
    let mut acl = vec![0u32; acl_size.div_ceil(size_of::<u32>())];
    let acl_ptr = acl.as_mut_ptr().cast();
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let descriptor_ptr = ptr::from_mut(&mut descriptor).cast();
    // SAFETY: the ACL buffer is aligned and sized for one full-access ACE with this SID.
    // The descriptor and the data referenced by the descriptor stay live through CreateFileW.
    if unsafe {
        InitializeAcl(acl_ptr, acl_size as u32, ACL_REVISION) == 0
            || AddAccessAllowedAce(acl_ptr, ACL_REVISION, FILE_ALL_ACCESS, sid) == 0
            || InitializeSecurityDescriptor(descriptor_ptr, SECURITY_DESCRIPTOR_REVISION) == 0
            || SetSecurityDescriptorOwner(descriptor_ptr, sid, 0) == 0
            || SetSecurityDescriptorDacl(descriptor_ptr, 1, acl_ptr, 0) == 0
            || SetSecurityDescriptorControl(descriptor_ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED)
                == 0
    } {
        return Err(io::Error::last_os_error());
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor_ptr,
        bInheritHandle: 0,
    };
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    // SAFETY: wide is NUL-terminated, and attributes points to the initialized descriptor.
    // Sharing reads and writes allows SQLite to populate the file while this handle pins it.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateFileW returned a new owned file handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// Removes all but the newest pre-upgrade copies. Databases moved aside are named
/// `<name>.v<N>.bak`, not `<name>.pre-v<N>.bak`, and are never removed.
fn remove_old_upgrade_backups(path: &Path) -> std::io::Result<()> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(());
    };
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let prefix = format!("{}.pre-v", name.to_string_lossy());
    let mut backups = Vec::new();
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".bak") {
            backups.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    backups.sort_by(|a, b| b.cmp(a));
    for (_, backup) in backups.into_iter().skip(KEPT_UPGRADE_BACKUPS) {
        std::fs::remove_file(backup)?;
    }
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

        match lock.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                let remaining = lock_wait.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(StoreError::Open(
                        crate::StoreOpenError::CoordinatorAlreadyRunning,
                    ));
                }
                std::thread::sleep(COORDINATOR_LOCK_RETRY_INTERVAL.min(remaining));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests;
