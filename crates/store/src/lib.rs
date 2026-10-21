use fs4::{FileExt, TryLockError};
use hull_core::{
    Actor, AggregateId, CommandId, ContentHash, DomainEvent, EventCursor, EventEnvelope, EventId,
    Generation, OwnerFence, ProjectId, QueueItemCloseReason, QueueItemId, Scope, SeatId, TaskId,
    Timestamp, WakeId,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use thiserror::Error;

const SQLITE_MIN_VERSION: i32 = 3_051_003;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database coordinator is already running")]
    CoordinatorAlreadyRunning,
    #[error("linked SQLite {found} is below required version 3.51.3")]
    SqliteTooOld { found: String },
    #[error("database operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("filesystem operation failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization failed: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("database mutex was poisoned")]
    Poisoned,
    #[error("command ID was previously used with a different payload")]
    CommandPayloadConflict,
    #[error("project does not exist")]
    ProjectNotFound,
    #[error("task does not exist")]
    TaskNotFound,
    #[error("queue item does not exist")]
    QueueItemNotFound,
    #[error("queue item is not active")]
    QueueItemNotActive,
    #[error("queue item owner does not match the command")]
    WrongOwner,
    #[error("owner fence is stale or expired")]
    StaleFence,
    #[error("handoff source and successor must differ")]
    SelfHandoff,
    #[error("handoff must transfer to a different seat")]
    SameOwnerHandoff,
    #[error("close reason and successor do not agree")]
    InvalidCloseSuccessor,
    #[error("snapshot or event query exceeded the configured limit")]
    LimitExceeded,
    #[error("database result was malformed")]
    MalformedRecord,
}

#[derive(Clone)]
pub struct Store {
    inner: Arc<StoreInner>,
}

struct StoreInner {
    connection: Mutex<Connection>,
    _coordinator_lock: File,
    path: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommitReceipt {
    pub command_id: CommandId,
    pub first_cursor: Option<EventCursor>,
    pub last_cursor: Option<EventCursor>,
    pub task: Option<TaskId>,
    pub queue_item: Option<QueueItemId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnerLease {
    pub fence: OwnerFence,
    pub expires_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct QueueItemSnapshot {
    pub id: QueueItemId,
    pub task: TaskId,
    pub owner: SeatId,
    pub state: String,
    pub predecessor: Option<QueueItemId>,
    pub successor: Option<QueueItemId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TaskSnapshot {
    pub id: TaskId,
    pub title: String,
    pub queue_items: Vec<QueueItemSnapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SnapshotWithCursor {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub tasks: Vec<TaskSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventPage {
    pub events: Vec<EventEnvelope>,
    pub next_cursor: EventCursor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WakeIntent {
    pub id: WakeId,
    pub project: ProjectId,
    pub task: TaskId,
    pub target: SeatId,
    pub state: WakeState,
    pub attempts: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeState {
    Pending,
    Delivered,
}

#[derive(Serialize)]
struct CommandPayload<T> {
    kind: &'static str,
    data: T,
}

impl Store {
    /// Opens a local `SQLite` database and holds an exclusive coordinator lock until drop.
    ///
    /// # Errors
    ///
    /// Returns an error if the lock is held, the linked `SQLite` version or durability settings
    /// are unsupported, or opening and migrating the database fails.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)?;
        }
        let lock_path = coordinator_lock_path(&path);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        match FileExt::try_lock(&lock) {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(StoreError::CoordinatorAlreadyRunning),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }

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
                _coordinator_lock: lock,
                path,
            }),
        })
    }

    #[must_use]
    pub fn database_path(&self) -> &Path {
        &self.inner.path
    }

    #[must_use]
    pub fn linked_sqlite_version() -> &'static str {
        rusqlite::version()
    }

    /// Rechecks the durability settings on the live writer connection.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection is poisoned or any required pragma is no longer set.
    pub fn verify_durability(&self) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let foreign_keys: i64 =
                connection.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
            let journal_mode: String =
                connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
            let synchronous: i64 =
                connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
            if foreign_keys != 1 || !journal_mode.eq_ignore_ascii_case("wal") || synchronous != 2 {
                return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
            }
            Ok(())
        })
    }

    /// Creates a project-scoped task and its initial queue obligation atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt, the project is missing,
    /// or any database or serialization operation fails.
    pub fn create_task(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        title: &str,
        queue_item: QueueItemId,
        owner: SeatId,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("create_task", &(project, task, title, queue_item, owner))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id = ?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::ProjectNotFound);
            }
            transaction.execute(
                "INSERT INTO tasks(id, project_id, title) VALUES (?1, ?2, ?3)",
                params![task.to_string(), project.to_string(), title],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state) VALUES (?1, ?2, ?3, 'pending')",
                params![queue_item.to_string(), task.to_string(), owner.to_string()],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let start = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                1,
                command_id,
                Actor::User,
                DomainEvent::TaskCreated {
                    task,
                    title: title.to_owned(),
                },
            )?;
            let last = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(queue_item),
                1,
                command_id,
                Actor::User,
                DomainEvent::QueueItemCreated {
                    task,
                    item: queue_item,
                    owner,
                    predecessor: None,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(start),
                last_cursor: Some(last),
                task: Some(task),
                queue_item: Some(queue_item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Closes a pending queue item, creates its successor, emits ordered events and records a wake.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt, the fence or owner is
    /// invalid, the source is not active, or any database or serialization operation fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn handoff(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        if source == successor {
            return Err(StoreError::SelfHandoff);
        }
        if from_owner == to_owner {
            return Err(StoreError::SameOwnerHandoff);
        }
        if fence.seat != from_owner {
            return Err(StoreError::WrongOwner);
        }
        let wake = WakeId::new();
        let payload_hash = payload_hash(
            "handoff",
            &(task, source, successor, from_owner, to_owner, fence),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // Receipt identity is checked before source state so retries remain valid after commit.
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<(String, String, String, Option<String>)> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id, q.owner, q.successor FROM queue_items q JOIN tasks t ON t.id = q.task_id WHERE q.id = ?1 AND q.state = 'pending'",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, old_successor)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id = ?1)",
                    [source.to_string()],
                    |row| row.get(0),
                )?;
                return Err(if exists { StoreError::QueueItemNotActive } else { StoreError::QueueItemNotFound });
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != from_owner {
                return Err(StoreError::WrongOwner);
            }
            if old_successor.is_some() {
                return Err(StoreError::QueueItemNotActive);
            }
            let target_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects p JOIN tasks t ON t.project_id=p.id WHERE p.id=?1 AND t.id=?2)",
                params![project.to_string(), task.to_string()],
                |row| row.get(0),
            )?;
            if !target_exists {
                return Err(StoreError::TaskNotFound);
            }
            transaction.execute(
                "UPDATE queue_items SET state='handed_off', successor=?2, version=version+1 WHERE id=?1 AND state='pending'",
                params![source.to_string(), successor.to_string()],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state, predecessor) VALUES (?1, ?2, ?3, 'pending', ?4)",
                params![successor.to_string(), task.to_string(), to_owner.to_string(), source.to_string()],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let first = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                2,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemClosed { task, item: source, reason: QueueItemCloseReason::HandedOff, successor: Some(successor) },
            )?;
            append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                3,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemHandedOff { task, source, successor, from_owner, to_owner },
            )?;
            let last = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(successor),
                1,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemCreated { task, item: successor, owner: to_owner, predecessor: Some(source) },
            )?;
            transaction.execute(
                "INSERT INTO wake_intents(id, project_id, task_id, target_seat, state) VALUES (?1, ?2, ?3, ?4, 'pending')",
                params![wake.to_string(), project.to_string(), task.to_string(), to_owner.to_string()],
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(first),
                last_cursor: Some(last),
                task: Some(task),
                queue_item: Some(successor),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Closes an active queue item as completed or cancelled without creating a successor.
    ///
    /// `HandedOff` is rejected here because only [`Store::handoff`] may create a successor.
    ///
    /// # Errors
    ///
    /// Returns an error if the reason is `HandedOff`, the command conflicts with an earlier
    /// receipt, the owner fence is invalid, the queue item is not active, or persistence fails.
    pub fn close_queue_item(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        owner: SeatId,
        reason: QueueItemCloseReason,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        let state = match reason {
            QueueItemCloseReason::Completed => "completed",
            QueueItemCloseReason::Cancelled => "cancelled",
            QueueItemCloseReason::HandedOff => return Err(StoreError::InvalidCloseSuccessor),
        };
        if fence.seat != owner {
            return Err(StoreError::WrongOwner);
        }
        let payload_hash = payload_hash("close_queue_item", &(task, item, owner, reason, fence))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<(String, String, String)> = transaction
                .query_row(
                    "SELECT t.project_id,q.task_id,q.owner FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1 AND q.state='pending' AND q.successor IS NULL",
                    [item.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id=?1)",
                    [item.to_string()],
                    |row| row.get(0),
                )?;
                return Err(if exists {
                    StoreError::QueueItemNotActive
                } else {
                    StoreError::QueueItemNotFound
                });
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != owner {
                return Err(StoreError::WrongOwner);
            }
            transaction.execute(
                "UPDATE queue_items SET state=?2,version=version+1 WHERE id=?1 AND state='pending'",
                params![item.to_string(), state],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(item),
                2,
                command_id,
                Actor::Seat(owner),
                DomainEvent::QueueItemClosed {
                    task,
                    item,
                    reason,
                    successor: None,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: Some(item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a project and records its creation event atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the command conflicts with an earlier receipt or any database or
    /// serialization operation fails.
    pub fn create_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("create_project", &(project, name))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            transaction.execute(
                "INSERT INTO projects(id, name) VALUES (?1, ?2)",
                params![project.to_string(), name],
            )?;
            let scope = Scope::new(project, None, None).map_err(|_| StoreError::MalformedRecord)?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                1,
                command_id,
                Actor::User,
                DomainEvent::ProjectCreated {
                    name: name.to_owned(),
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Acquires or replaces an expired owner lease with a strictly newer generation.
    ///
    /// # Errors
    ///
    /// Returns an error if the lease is unexpired, the expiry is invalid, or database access fails.
    pub fn acquire_owner(
        &self,
        seat: SeatId,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, StoreError> {
        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing: Option<(i64, String)> = transaction.query_row(
                "SELECT generation, expires_at FROM owner_leases WHERE seat_id=?1",
                [seat.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let generation = match existing {
                Some((_generation, expiry)) if is_unexpired(&expiry, chrono::Utc::now()) => return Err(StoreError::StaleFence),
                Some((generation, _)) => generation.checked_add(1).ok_or(StoreError::StaleFence)?,
                None => 1,
            };
            transaction.execute(
                "INSERT INTO owner_leases(seat_id,generation,holder,expires_at) VALUES(?1,?2,?3,?4) ON CONFLICT(seat_id) DO UPDATE SET generation=excluded.generation, holder=excluded.holder, expires_at=excluded.expires_at",
                params![seat.to_string(), generation, holder, expires_at.as_utc().to_rfc3339()],
            )?;
            transaction.commit()?;
            let generation = Generation::new(
                u64::try_from(generation).map_err(|_| StoreError::MalformedRecord)?,
            )
            .map_err(|_| StoreError::MalformedRecord)?;
            Ok(OwnerLease { fence: OwnerFence::new(seat, generation), expires_at })
        })
    }

    /// Reads a coherent project snapshot and the event cursor from one `SQLite` transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unavailable or a persisted record cannot be decoded.
    pub fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor = current_cursor(&transaction)?;
            let mut task_statement = transaction.prepare("SELECT id,title FROM tasks WHERE project_id=?1 ORDER BY id")?;
            let task_rows = task_statement.query_map([project.to_string()], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
            let mut tasks = Vec::new();
            for row in task_rows {
                let (id, title) = row?;
                let task_id = parse_id::<TaskId>(&id)?;
                let mut queue_statement = transaction.prepare("SELECT id,owner,state,predecessor,successor FROM queue_items WHERE task_id=?1 ORDER BY rowid")?;
                let rows = queue_statement.query_map([id], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,Option<String>>(4)?)))?;
                let mut queue_items = Vec::new();
                for row in rows {
                    let (id, owner, state, predecessor, successor) = row?;
                    queue_items.push(QueueItemSnapshot {
                        id: parse_id(&id)?, task: task_id, owner: parse_id(&owner)?, state,
                        predecessor: predecessor.map(|value| parse_id(&value)).transpose()?,
                        successor: successor.map(|value| parse_id(&value)).transpose()?,
                    });
                }
                drop(queue_statement);
                tasks.push(TaskSnapshot { id: task_id, title, queue_items });
            }
            drop(task_statement);
            transaction.commit()?;
            Ok(SnapshotWithCursor { project, cursor, tasks })
        })
    }

    /// Reads at most `limit` events strictly after `cursor` for one project.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid limit/cursor, a database failure, or malformed event data.
    pub fn events_after(
        &self,
        project: ProjectId,
        cursor: EventCursor,
        limit: usize,
    ) -> Result<EventPage, StoreError> {
        if limit == 0 || limit > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor_value = i64::try_from(cursor.get()).map_err(|_| StoreError::LimitExceeded)?;
            let limit = i64::try_from(limit).map_err(|_| StoreError::LimitExceeded)?;
            let events = {
                let mut statement = transaction.prepare("SELECT payload FROM events WHERE project_id=?1 AND cursor>?2 ORDER BY cursor LIMIT ?3")?;
                let rows = statement.query_map(params![project.to_string(), cursor_value, limit], |row| row.get::<_, String>(0))?;
                let mut events = Vec::new();
                for row in rows { events.push(serde_json::from_str(&row?)?); }
                events
            };
            let next_cursor = events.last().map_or(cursor, |event: &EventEnvelope| event.cursor);
            transaction.commit()?;
            Ok(EventPage { events, next_cursor })
        })
    }

    /// Lists undelivered wake intents for a project in insertion order.
    ///
    /// # Errors
    ///
    /// Returns an error if the database is unavailable or a persisted wake is malformed.
    pub fn pending_wakes(&self, project: ProjectId) -> Result<Vec<WakeIntent>, StoreError> {
        self.with_connection(|connection| {
            let mut statement = connection.prepare("SELECT id,project_id,task_id,target_seat,state,attempts FROM wake_intents WHERE project_id=?1 AND state='pending' ORDER BY rowid")?;
            let rows = statement.query_map([project.to_string()], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,String>(3)?,row.get::<_,String>(4)?,row.get::<_,i64>(5)?)))?;
            let mut wakes = Vec::new();
            for row in rows {
                let (id, project, task, target, state, attempts) = row?;
                wakes.push(WakeIntent {
                    id: parse_id(&id)?,
                    project: parse_id(&project)?,
                    task: parse_id(&task)?,
                    target: parse_id(&target)?,
                    state: parse_wake_state(&state)?,
                    attempts: u32::try_from(attempts).map_err(|_| StoreError::MalformedRecord)?,
                });
            }
            Ok(wakes)
        })
    }

    /// Marks a pending wake as delivered after the external notification succeeds.
    ///
    /// # Errors
    ///
    /// Returns an error if the wake is not pending or the database is unavailable.
    pub fn mark_wake_delivered(&self, wake: WakeId) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let changed = connection.execute("UPDATE wake_intents SET state='delivered', attempts=attempts+1 WHERE id=?1 AND state='pending'", [wake.to_string()])?;
            if changed == 0 { return Err(StoreError::MalformedRecord); }
            Ok(())
        })
    }

    fn with_connection<T>(
        &self,
        operation: impl FnOnce(&mut MutexGuard<'_, Connection>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut connection = self
            .inner
            .connection
            .lock()
            .map_err(|_| StoreError::Poisoned)?;
        operation(&mut connection)
    }
}

fn coordinator_lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > 1 {
        return Err(StoreError::Sqlite(rusqlite::Error::InvalidQuery));
    }
    if version == 1 {
        return Ok(());
    }
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    transaction.execute_batch(
        "CREATE TABLE projects(id TEXT PRIMARY KEY, name TEXT NOT NULL);
         CREATE TABLE tasks(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), title TEXT NOT NULL);
         CREATE TABLE queue_items(id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), owner TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','completed','cancelled','handed_off')), predecessor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED, successor TEXT REFERENCES queue_items(id) DEFERRABLE INITIALLY DEFERRED, version INTEGER NOT NULL DEFAULT 1);
         CREATE UNIQUE INDEX one_pending_queue_item_per_task ON queue_items(task_id) WHERE state='pending';
         CREATE TABLE events(cursor INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT NOT NULL UNIQUE, project_id TEXT NOT NULL REFERENCES projects(id), payload TEXT NOT NULL);
         CREATE TABLE receipts(command_id TEXT PRIMARY KEY, payload_hash TEXT NOT NULL, receipt_json TEXT NOT NULL);
         CREATE TABLE wake_intents(id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), task_id TEXT NOT NULL REFERENCES tasks(id), target_seat TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','delivered')), attempts INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE owner_leases(seat_id TEXT PRIMARY KEY, generation INTEGER NOT NULL CHECK(generation > 0), holder TEXT NOT NULL, expires_at TEXT NOT NULL);
         PRAGMA user_version=1;"
    )?;
    transaction.commit()?;
    Ok(())
}

fn payload_hash<T: Serialize>(kind: &'static str, data: &T) -> Result<ContentHash, StoreError> {
    let encoded = serde_json::to_vec(&CommandPayload { kind, data })?;
    Ok(ContentHash::sha256(&encoded))
}

fn replay_receipt(
    transaction: &Transaction<'_>,
    command_id: CommandId,
    payload_hash: &ContentHash,
) -> Result<Option<CommitReceipt>, StoreError> {
    let stored: Option<(String, String)> = transaction
        .query_row(
            "SELECT payload_hash,receipt_json FROM receipts WHERE command_id=?1",
            [command_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match stored {
        Some((hash, receipt)) if hash == payload_hash.as_str() => {
            Ok(Some(serde_json::from_str(&receipt)?))
        }
        Some(_) => Err(StoreError::CommandPayloadConflict),
        None => Ok(None),
    }
}

fn save_receipt(
    transaction: &Transaction<'_>,
    payload_hash: &ContentHash,
    receipt: &CommitReceipt,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO receipts(command_id,payload_hash,receipt_json) VALUES(?1,?2,?3)",
        params![
            receipt.command_id.to_string(),
            payload_hash.as_str(),
            serde_json::to_string(receipt)?
        ],
    )?;
    Ok(())
}

fn append_event(
    transaction: &Transaction<'_>,
    scope: &Scope,
    aggregate: AggregateId,
    aggregate_version: u64,
    command_id: CommandId,
    actor: Actor,
    event: DomainEvent,
) -> Result<EventCursor, StoreError> {
    let event_id = EventId::new();
    let event = EventEnvelope {
        id: event_id,
        cursor: EventCursor::ZERO,
        schema_version: 1,
        scope: scope.clone(),
        aggregate,
        aggregate_version,
        correlation: command_id,
        causation: None,
        actor,
        occurred_at: Timestamp::now(),
        event,
    };
    transaction.execute(
        "INSERT INTO events(event_id,project_id,payload) VALUES(?1,?2,?3)",
        params![
            event_id.to_string(),
            scope.project().to_string(),
            serde_json::to_string(&event)?
        ],
    )?;
    let cursor = EventCursor::new(
        u64::try_from(transaction.last_insert_rowid()).map_err(|_| StoreError::MalformedRecord)?,
    );
    let mut event = event;
    event.cursor = cursor;
    transaction.execute(
        "UPDATE events SET payload=?2 WHERE cursor=?1",
        params![
            i64::try_from(cursor.get()).map_err(|_| StoreError::MalformedRecord)?,
            serde_json::to_string(&event)?
        ],
    )?;
    Ok(cursor)
}

fn current_cursor(transaction: &Transaction<'_>) -> Result<EventCursor, StoreError> {
    let cursor: i64 =
        transaction.query_row("SELECT COALESCE(MAX(cursor),0) FROM events", [], |row| {
            row.get(0)
        })?;
    Ok(EventCursor::new(
        u64::try_from(cursor).map_err(|_| StoreError::MalformedRecord)?,
    ))
}

fn validate_fence(transaction: &Transaction<'_>, fence: OwnerFence) -> Result<(), StoreError> {
    let current: Option<(i64, String)> = transaction
        .query_row(
            "SELECT generation,expires_at FROM owner_leases WHERE seat_id=?1",
            [fence.seat.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match current {
        Some((generation, expiry))
            if generation == i64::try_from(fence.generation.get()).unwrap_or(i64::MAX)
                && is_unexpired(&expiry, chrono::Utc::now()) =>
        {
            Ok(())
        }
        _ => Err(StoreError::StaleFence),
    }
}

fn is_unexpired(expiry: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(expiry)
        .is_ok_and(|expiry| expiry.with_timezone(&chrono::Utc) > now)
}

fn parse_wake_state(value: &str) -> Result<WakeState, StoreError> {
    match value {
        "pending" => Ok(WakeState::Pending),
        "delivered" => Ok(WakeState::Delivered),
        _ => Err(StoreError::MalformedRecord),
    }
}

fn parse_id<T: for<'de> Deserialize<'de>>(value: &str) -> Result<T, StoreError> {
    Ok(serde_json::from_value(serde_json::Value::String(
        value.to_owned(),
    ))?)
}
