use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, DomainEvent, EventCursor, MissionId,
    ProjectId, QueueItemId, Scope, SeatId, SliceId, SourceRevision, Store, StoreError, TaskId,
    Timestamp, append_event, lifecycle, next_aggregate_version, parse_id, parse_timestamp,
    payload_hash, project_receipt, replay_receipt, save_receipt, timestamp_text,
    validate_project_exists,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod seat;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: ProjectId,
    pub name: String,
    /// Canonical root for new projects. `None` is retained for legacy project rows.
    pub root: Option<PathBuf>,
    /// `None` only represents a project that predates the roster migration.
    pub created_at: Option<Timestamp>,
}

/// One persisted project in the user-visible project list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListItem {
    pub id: ProjectId,
    pub name: String,
    /// Canonical workspace root, absent only for projects created before roots were persisted.
    pub root: Option<PathBuf>,
    pub created_at: Option<Timestamp>,
    pub order: u64,
    /// Archived projects remain visible at the end of the list and can be restored.
    pub archived_at: Option<Timestamp>,
}

/// Bounded project list snapshot. `has_more` is explicit instead of silently hiding rows.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListPage {
    pub projects: Vec<ProjectListItem>,
    pub next_offset: Option<usize>,
}

/// One bounded project-list page and the durable journal high-water observed with it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectListSnapshot {
    pub page: ProjectListPage,
    pub cursor: EventCursor,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SeatRecord {
    pub id: SeatId,
    pub project: ProjectId,
    pub name: String,
    pub role: String,
    pub created_at: Timestamp,
    pub pod: Option<hull_core::PodId>,
}

/// A named project-local team pod.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PodRecord {
    pub id: hull_core::PodId,
    pub project: ProjectId,
    pub name: String,
    pub created_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectRoster {
    pub project: ProjectRecord,
    pub pods: Vec<PodRecord>,
    pub seats: Vec<SeatRecord>,
    pub cursor: EventCursor,
    pub has_more: bool,
}

/// Continuation bounded to seats whose creation events existed on the first page.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectSeatCursor {
    pub project: ProjectId,
    /// Highest project event cursor observed on the first page.
    pub high_water: i64,
    pub created_at: String,
    pub seat: SeatId,
}

/// One page from the roster frozen at the first page's project event high-water.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectSeatPage {
    pub seats: Vec<SeatRecord>,
    pub next_cursor: Option<ProjectSeatCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateMissionInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub mission: MissionId,
    pub name: String,
    pub goal: Option<String>,
    pub done_condition: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateSliceInput {
    pub command_id: CommandId,
    pub parent: Scope,
    pub slice: SliceId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateWorkInput {
    pub command_id: CommandId,
    pub task: TaskId,
    pub scope: Scope,
    pub title: String,
    pub outcome: String,
    pub done_condition: String,
    pub first_obligation: QueueItemId,
    pub owner: SeatId,
    pub source_revision: Option<SourceRevision>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueItemState {
    Pending,
    Completed,
    Cancelled,
    HandedOff,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkObligationRecord {
    pub id: QueueItemId,
    pub owner: SeatId,
    pub state: QueueItemState,
    pub queue_version: u64,
    pub predecessor: Option<QueueItemId>,
    pub successor: Option<QueueItemId>,
    pub blocked_reason: Option<String>,
    /// Durable predecessor context, present only on obligations created by contextual handoff.
    #[serde(default)]
    pub handoff: Option<WorkHandoffRecord>,
}

/// Context and immutable chain attribution for a handed-off successor obligation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkHandoffRecord {
    pub task: TaskId,
    pub source: QueueItemId,
    pub successor: QueueItemId,
    pub from_owner: SeatId,
    pub to_owner: SeatId,
    pub context: hull_core::WorkHandoffContext,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkEvidenceRecord {
    pub task: TaskId,
    pub item: QueueItemId,
    pub artifact: ArtifactRef,
    pub actor: Actor,
    pub attached_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkAcceptanceRecord {
    pub revision: u64,
    pub actor: Actor,
    pub accepted_at: Timestamp,
    pub evidence: Vec<ArtifactRef>,
    #[serde(default)]
    pub outcome_revision: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkOutcomeRecord {
    pub revision: u64,
    pub result: String,
    pub actor: Actor,
    pub declared_at: Timestamp,
    pub source_item: QueueItemId,
    pub source_run: hull_core::RunId,
    pub source_attempt: hull_core::AttemptId,
    pub evidence: Vec<ArtifactRef>,
    pub current: bool,
    pub accepted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkCancellationRecord {
    pub revision: u64,
    pub reason: String,
    pub actor: Actor,
    pub declared_at: Timestamp,
    pub source_item: QueueItemId,
    pub source_run: hull_core::RunId,
    pub source_attempt: hull_core::AttemptId,
    pub evidence: Vec<ArtifactRef>,
    /// Whether this persisted declaration still governs the work. Evidence attachment may advance
    /// the work revision without superseding cancellation.
    pub current: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkSnapshot {
    pub task: TaskId,
    pub scope: Scope,
    pub title: String,
    pub outcome: String,
    pub done_condition: String,
    pub revision: u64,
    pub execution_input: Option<hull_core::WorkExecutionInputPin>,
    pub obligations: Vec<WorkObligationRecord>,
    pub evidence: Vec<WorkEvidenceRecord>,
    #[serde(default)]
    pub completion: Option<WorkOutcomeRecord>,
    #[serde(default)]
    pub cancellation: Option<WorkCancellationRecord>,
    pub acceptance: Option<WorkAcceptanceRecord>,
    pub cursor: EventCursor,
}

pub(super) const MAX_PROJECT_ROSTER_LIMIT: usize = 500;

impl Store {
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
        self.create_project_inner(command_id, project, name, None)
    }

    /// Creates a project with a canonical absolute workspace root.
    ///
    /// # Errors
    ///
    /// Returns an error if the root is not absolute or UTF-8, or if persistence fails.
    pub fn create_project_with_root(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
        root: &Path,
    ) -> Result<CommitReceipt, StoreError> {
        if !root.is_absolute() {
            return Err(StoreError::InvalidProjectRoot);
        }
        if root.to_str().is_none() {
            return Err(StoreError::InvalidProjectRoot);
        }
        self.create_project_inner(command_id, project, name, Some(root))
    }

    fn create_project_inner(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
        root: Option<&Path>,
    ) -> Result<CommitReceipt, StoreError> {
        let name = super::normalize_project_name(name)?;
        let root_text = root
            .map(|path| path.to_str().ok_or(StoreError::InvalidProjectRoot))
            .transpose()?;
        let payload_hash = if let Some(root) = root_text {
            payload_hash("create_project", &(project, &name, root))?
        } else {
            payload_hash("create_project", &(project, &name))?
        };
        let created_at = Timestamp::now();
        let receipt = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            let sort_order: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
                [],
                |row| row.get(0),
            )?;
            transaction.execute(
                "INSERT INTO projects(id, name, created_at, root, sort_order) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    project.to_string(),
                    name,
                    created_at
                        .as_utc()
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
                    root_text,
                    sort_order
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let root = root.map(Path::to_path_buf);
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectCreated {
                    name: name.clone(),
                    root,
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
        })?;
        Ok(receipt)
    }

    /// Reads a bounded project list in active-first, persisted order.
    ///
    /// # Errors
    ///
    /// Returns an error if the limit or offset is invalid, or if reading the database fails.
    pub fn list_projects(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, StoreError> {
        let (query_limit, query_offset, next_offset) = Self::project_list_bounds(offset, limit)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let page = Self::read_project_list_page(
                &transaction,
                query_limit,
                query_offset,
                next_offset,
                limit,
            )?;
            transaction.commit()?;
            Ok(page)
        })
    }

    /// Reads a bounded page and the journal high-water from the same SQLite snapshot.
    ///
    /// Consumers can subscribe strictly after `cursor` without missing a project-list mutation
    /// committed between the page read and subscription.
    ///
    /// # Errors
    ///
    /// Returns an error if the limit or offset is invalid, or if reading the database fails.
    pub fn project_list_snapshot(
        &self,
        offset: usize,
        limit: usize,
    ) -> Result<ProjectListSnapshot, StoreError> {
        let (query_limit, query_offset, next_offset) = Self::project_list_bounds(offset, limit)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let page = Self::read_project_list_page(
                &transaction,
                query_limit,
                query_offset,
                next_offset,
                limit,
            )?;
            let cursor = super::current_cursor(&transaction)?;
            transaction.commit()?;
            Ok(ProjectListSnapshot { page, cursor })
        })
    }
    fn project_list_bounds(offset: usize, limit: usize) -> Result<(i64, i64, usize), StoreError> {
        if limit == 0 || limit > super::MAX_PROJECT_LIST_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(limit + 1)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let query_offset = i64::try_from(offset)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let next_offset = offset.checked_add(limit).ok_or(StoreError::LimitExceeded)?;
        Ok((query_limit, query_offset, next_offset))
    }

    fn read_project_list_page(
        transaction: &rusqlite::Transaction<'_>,
        query_limit: i64,
        query_offset: i64,
        next_offset: usize,
        limit: usize,
    ) -> Result<ProjectListPage, StoreError> {
        let mut statement = transaction.prepare(
            "SELECT id,name,root,created_at,sort_order,archived_at
           FROM projects
          ORDER BY (archived_at IS NOT NULL),sort_order,id
          LIMIT ?1 OFFSET ?2",
        )?;
        let mut rows = statement.query(params![query_limit, query_offset])?;
        let mut projects = Vec::with_capacity(limit);
        let mut has_more = false;
        while let Some(row) = rows.next()? {
            if projects.len() == limit {
                has_more = true;
                break;
            }
            let id = parse_id(&row.get::<_, String>(0)?)?;
            let root = row.get::<_, Option<String>>(2)?.map(PathBuf::from);
            let created_at = row
                .get::<_, Option<String>>(3)?
                .as_deref()
                .map(parse_timestamp)
                .transpose()?;
            let order = u64::try_from(row.get::<_, i64>(4)?)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let archived_at = row
                .get::<_, Option<String>>(5)?
                .as_deref()
                .map(parse_timestamp)
                .transpose()?;
            projects.push(ProjectListItem {
                id,
                name: row.get(1)?,
                root,
                created_at,
                order,
                archived_at,
            });
        }
        Ok(ProjectListPage {
            projects,
            next_offset: has_more.then_some(next_offset),
        })
    }

    /// Renames a project with receipt and event committed atomically.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist, the name is invalid, or persistence fails.
    pub fn rename_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        name: &str,
    ) -> Result<CommitReceipt, StoreError> {
        let name = super::normalize_project_name(name)?;
        let payload_hash = payload_hash("rename_project", &(project, &name))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_project_exists(&transaction, project)?;
            transaction.execute(
                "UPDATE projects SET name=?2 WHERE id=?1",
                params![project.to_string(), name],
            )?;
            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectRenamed { name },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Archives or restores a project. Restoring appends it to the active list.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist or persistence fails.
    pub fn set_project_archived(
        &self,
        command_id: CommandId,
        project: ProjectId,
        archived: bool,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current: Option<Option<String>> = transaction
                .query_row(
                    "SELECT archived_at FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current) = current else {
                return Err(StoreError::ProjectNotFound);
            };
            if current.is_some() == archived {
                let receipt = project_receipt(command_id, None);
                transaction.commit()?;
                return Ok(receipt);
            }
            let archived_at = archived.then(Timestamp::now);
            let order = if archived {
                None
            } else {
                Some(transaction.query_row(
                    "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM projects WHERE archived_at IS NULL",
                    [],
                    |row| row.get::<_, i64>(0),
                )?)
            };
            transaction.execute(
                "UPDATE projects SET archived_at=?2,sort_order=COALESCE(?3,sort_order) WHERE id=?1",
                params![project.to_string(), archived_at.map(timestamp_text), order],
            )?;
            let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectArchived { archived_at },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Moves an active project before another active project, or to the end when `before` is None.
    ///
    /// # Errors
    ///
    /// Returns an error if either project is missing or archived, or if persistence fails.
    pub fn reorder_project(
        &self,
        command_id: CommandId,
        project: ProjectId,
        before: Option<ProjectId>,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut statement = transaction.prepare(
                "SELECT id FROM projects WHERE archived_at IS NULL ORDER BY sort_order,id",
            )?;
            let mut rows = statement.query([])?;
            let mut ids = Vec::new();
            while let Some(row) = rows.next()? {
                ids.push(parse_id(&row.get::<_, String>(0)?)?);
            }
            drop(rows);
            drop(statement);
            if !ids.contains(&project) {
                let exists = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                    [project.to_string()],
                    |row| row.get::<_, bool>(0),
                )?;
                return Err(if exists {
                    StoreError::ProjectArchived
                } else {
                    StoreError::ProjectNotFound
                });
            }
            if before == Some(project) || before.is_some_and(|target| !ids.contains(&target)) {
                return Err(StoreError::InvalidProjectOrderTarget);
            }
            let old = ids
                .iter()
                .position(|id| *id == project)
                .ok_or(StoreError::MalformedRecord)?;
            ids.remove(old);
            let new = before
                .and_then(|target| ids.iter().position(|id| *id == target))
                .unwrap_or(ids.len());
            ids.insert(new, project);
            let mut unchanged = true;
            for (index, id) in ids.iter().enumerate() {
                let order = transaction.query_row(
                    "SELECT sort_order FROM projects WHERE id=?1",
                    [id.to_string()],
                    |row| row.get::<_, i64>(0),
                )?;
                if usize::try_from(order).ok() != Some(index) {
                    unchanged = false;
                }
            }
            if unchanged {
                let receipt = project_receipt(command_id, None);
                transaction.commit()?;
                return Ok(receipt);
            }
            for (order, id) in ids.into_iter().enumerate() {
                transaction.execute(
                    "UPDATE projects SET sort_order=?2 WHERE id=?1",
                    params![
                        id.to_string(),
                        i64::try_from(order).map_err(|source| StoreError::caused(
                            StoreError::LimitExceeded,
                            source
                        ))?
                    ],
                )?;
            }
            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Project(project),
                next_aggregate_version(&transaction, "project", &project.to_string())?,
                command_id,
                Actor::User,
                DomainEvent::ProjectReordered { before },
            )?;
            let receipt = project_receipt(command_id, Some(cursor));
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Creates a durable project member with a descriptive role.
    ///
    /// # Errors
    ///
    /// Returns an error if the project does not exist, the seat ID is already registered, the
    /// role is invalid, the command payload conflicts with an earlier receipt, or persistence fails.
    pub fn create_seat(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        name: &str,
        role: &str,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash("create_seat", &(project, seat, name, role))?;
        let created_at = Timestamp::now();
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if role.trim().is_empty()
                || role.chars().count() > 128
                || role.chars().any(char::is_control)
            {
                return Err(StoreError::InvalidSeatRole);
            }
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let seat_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM seats WHERE id=?1)",
                [seat.to_string()],
                |row| row.get(0),
            )?;
            if seat_exists {
                return Err(StoreError::SeatAlreadyExists);
            }
            transaction.execute(
                "INSERT INTO seats(id,project_id,name,role,created_at) VALUES (?1,?2,?3,?4,?5)",
                params![
                    seat.to_string(),
                    project.to_string(),
                    name,
                    role,
                    created_at
                        .as_utc()
                        .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
                ],
            )?;
            lifecycle::initialize_seat_lifecycle(&transaction, project, seat, created_at)?;
            transaction.execute(
                "INSERT INTO seat_delivery_controls(project_id,seat_id,desired_policy,control_revision) VALUES(?1,?2,'automatic',0)",
                params![project.to_string(), seat.to_string()],
            )?;
            let scope = Scope::new(project, None, None)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(seat),
                1,
                command_id,
                Actor::User,
                DomainEvent::SeatCreated {
                    seat,
                    name: name.to_owned(),
                    role: role.to_owned(),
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

    /// Reads a coherent, bounded project roster and its latest project event cursor.
    ///
    /// The project timestamp is absent only for rows migrated from a schema that did not record it.
    /// Seats are ordered by creation time and then stable ID. `has_more` reports truncation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] when the project is absent or
    /// [`StoreError::LimitExceeded`] when `limit` is zero or exceeds 500.
    pub fn project_roster(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<ProjectRoster, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project_row: Option<(String, Option<String>, Option<String>)> = transaction
                .query_row(
                    "SELECT name,created_at,root FROM projects WHERE id=?1",
                    [project.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((name, created_at, root)) = project_row else {
                return Err(StoreError::ProjectNotFound);
            };
            let project_record = ProjectRecord {
                id: project,
                name,
                root: root.map(PathBuf::from),
                created_at: created_at
                    .as_deref()
                    .map(parse_timestamp)
                    .transpose()?,
            };
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at,pod_id FROM seats WHERE project_id=?1 ORDER BY created_at,id LIMIT ?2",
            )?;
            let mut rows = statement.query(params![
                project.to_string(),
                i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?
            ])?;
            let mut seats = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if seats.len() == limit {
                    has_more = true;
                    break;
                }
                seats.push(SeatRecord {
                    id: parse_id(&row.get::<_, String>(0)?)?,
                    project,
                    name: row.get(1)?,
                    role: row.get(2)?,
                    created_at: parse_timestamp(&row.get::<_, String>(3)?)?,
                    pod: row
                        .get::<_, Option<String>>(4)?
                        .as_deref()
                        .map(parse_id)
                        .transpose()?,
                });
            }
            drop(rows);
            drop(statement);
            let mut statement = transaction.prepare(
                "SELECT id,name,created_at FROM pods WHERE project_id=?1 ORDER BY created_at,id",
            )?;
            let pod_rows = statement.query_map([project.to_string()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            let mut pods = Vec::new();
            for row in pod_rows {
                let (id, name, created_at) = row?;
                pods.push(PodRecord {
                    id: parse_id(&id)?,
                    project,
                    name,
                    created_at: parse_timestamp(&created_at)?,
                });
            }
            drop(statement);
            let cursor = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get::<_, i64>(0),
            )?;
            transaction.commit()?;
            Ok(ProjectRoster {
                project: project_record,
                pods,
                seats,
                cursor: EventCursor::new(
                    u64::try_from(cursor).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ),
                has_more,
            })
        })
    }

    /// Reads a bounded page ordered by creation time and stable ID.
    /// The first page's project event high-water freezes membership, excluding seats created during
    /// continuation even if their timestamps sort before or within the existing roster.
    ///
    /// # Errors
    /// Returns `ProjectNotFound`, `LimitExceeded`, or a cursor error when the cursor is invalid.
    pub fn project_seat_page(
        &self,
        project: ProjectId,
        after: Option<&ProjectSeatCursor>,
        limit: usize,
    ) -> Result<ProjectSeatPage, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        if after.is_some_and(|cursor| cursor.project != project) {
            return Err(StoreError::InvalidProjectRosterCursor);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let current_high_water: i64 = transaction.query_row(
                "SELECT COALESCE(MAX(cursor),0) FROM events WHERE project_id=?1",
                [project.to_string()],
                |row| row.get(0),
            )?;
            let high_water = match after {
                Some(cursor)
                    if cursor.high_water > 0 && cursor.high_water <= current_high_water =>
                {
                    cursor.high_water
                }
                Some(_) => return Err(StoreError::InvalidProjectRosterCursor),
                None => current_high_water,
            };
            let mut statement = transaction.prepare(
                "SELECT id,name,role,created_at,pod_id FROM seats
                 WHERE project_id=?1
                 AND id IN (
                     SELECT json_extract(payload,'$.event.data.seat') FROM events
                     WHERE project_id=?1 AND cursor<=?2
                     AND json_extract(payload,'$.event.kind')='seat_created'
                 )
                 AND (?3 IS NULL OR created_at>?3 OR (created_at=?3 AND id>?4))
                 ORDER BY created_at,id LIMIT ?5",
            )?;
            let rows = statement.query_map(
                params![
                    project.to_string(),
                    high_water,
                    after.map(|cursor| cursor.created_at.as_str()),
                    after.map(|cursor| cursor.seat.to_string()),
                    i64::try_from(limit + 1)
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )?;
            let mut seats = Vec::new();
            let mut last_key = None;
            let mut has_more = false;
            for row in rows {
                let (id, name, role, created_at, pod) = row?;
                if seats.len() == limit {
                    has_more = true;
                    break;
                }
                let seat = parse_id(&id)?;
                let created_at_timestamp = parse_timestamp(&created_at)?;
                last_key = Some((created_at, seat));
                seats.push(SeatRecord {
                    id: seat,
                    project,
                    name,
                    role,
                    created_at: created_at_timestamp,
                    pod: pod.as_deref().map(parse_id).transpose()?,
                });
            }
            drop(statement);
            let next_cursor = has_more
                .then(|| {
                    last_key.map(|(created_at, seat)| ProjectSeatCursor {
                        project,
                        high_water,
                        created_at,
                        seat,
                    })
                })
                .flatten();
            transaction.commit()?;
            Ok(ProjectSeatPage { seats, next_cursor })
        })
    }
}
