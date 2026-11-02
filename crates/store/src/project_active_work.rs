use super::work_snapshot::load_cancellation;
use super::{
    EventCursor, ProjectId, Scope, SeatId, Store, StoreError, TaskId, WorkCancellationRecord,
    current_cursor, parse_id, validate_project_exists,
};
use hull_core::ViewAvailability;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// Maximum number of Active-work candidates returned for Project Home.
pub const MAX_PROJECT_ACTIVE_WORK_ITEMS: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PendingWorkObligations {
    pub count: usize,
    pub owner_seat_ids: Vec<SeatId>,
}

/// Task metadata and pending-obligation facts from one coherent Store read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkCandidate {
    pub task: TaskId,
    pub title: String,
    /// Absent when the task has no persisted `WorkSnapshot` intent. Do not infer project-only scope.
    pub scope: ViewAvailability<Scope>,
    /// Persisted cancellation declaration read with the rest of this page.
    #[serde(default)]
    pub cancellation: Option<WorkCancellationRecord>,
    pub pending_obligations: ViewAvailability<PendingWorkObligations>,
}

/// Bounded candidate set and durable work cursor from the same SQLite read transaction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProjectActiveWorkPage {
    pub project: ProjectId,
    pub items: Vec<ProjectActiveWorkCandidate>,
    pub has_more: bool,
    pub work_cursor: EventCursor,
}

impl Store {
    /// Reads project tasks with a pending obligation or a persisted running run, bounded to eight.
    ///
    /// Scope, cancellation, and pending-obligation facts, the candidate page, and `work_cursor` are
    /// read in one SQLite transaction. A task without a persisted `WorkSnapshot` has unavailable
    /// scope rather than an inferred project-only scope. `has_more` indicates another candidate.
    ///
    /// # Errors
    /// Returns an error if the project is missing, the database cannot be read, or persisted
    /// identifiers and scope data cannot be decoded.
    pub fn project_active_work(
        &self,
        project: ProjectId,
    ) -> Result<ProjectActiveWorkPage, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let work_cursor = current_cursor(&transaction)?;
            let query_limit = i64::try_from(MAX_PROJECT_ACTIVE_WORK_ITEMS + 1)
                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
            let task_rows = {
                let mut statement = transaction.prepare(
                    "SELECT t.id,t.title
                     FROM tasks t
                     WHERE t.project_id=?1
                       AND (
                         EXISTS(SELECT 1 FROM queue_items q WHERE q.task_id=t.id AND q.state='pending')
                         OR EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running')
                       )
                     ORDER BY
                       EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running') DESC,
                       t.id ASC
                     LIMIT ?2",
                )?;
                statement
                    .query_map(params![project.to_string(), query_limit], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let has_more = task_rows.len() > MAX_PROJECT_ACTIVE_WORK_ITEMS;
            let mut items = Vec::with_capacity(task_rows.len().min(MAX_PROJECT_ACTIVE_WORK_ITEMS));
            for (task_text, title) in task_rows.into_iter().take(MAX_PROJECT_ACTIVE_WORK_ITEMS) {
                let task = parse_id::<TaskId>(&task_text)?;
                let scope = load_scope(&transaction, project, task)?;
                let cancellation = load_cancellation(&transaction, task)?;
                let pending_obligations = load_pending_obligations(&transaction, task)?;
                items.push(ProjectActiveWorkCandidate {
                    task,
                    title,
                    scope,
                    cancellation,
                    pending_obligations: ViewAvailability::Available(pending_obligations),
                });
            }
            transaction.commit()?;
            Ok(ProjectActiveWorkPage {
                project,
                items,
                has_more,
                work_cursor,
            })
        })
    }
}

fn load_scope(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<ViewAvailability<Scope>, StoreError> {
    let row: Option<(Option<String>, Option<String>)> = transaction
        .query_row(
            "SELECT mission_id,slice_id FROM work_intents WHERE project_id=?1 AND task_id=?2",
            params![project.to_string(), task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((mission_text, slice_text)) = row else {
        return Ok(ViewAvailability::Unavailable);
    };
    let mission = mission_text.map(|value| parse_id(&value)).transpose()?;
    let slice = slice_text.map(|value| parse_id(&value)).transpose()?;
    let scope = Scope::new(project, mission, slice)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok(ViewAvailability::Available(scope))
}

fn load_pending_obligations(
    transaction: &rusqlite::Transaction<'_>,
    task: TaskId,
) -> Result<PendingWorkObligations, StoreError> {
    let count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM queue_items WHERE task_id=?1 AND state='pending'",
        [task.to_string()],
        |row| row.get(0),
    )?;
    let mut statement = transaction.prepare(
        "SELECT DISTINCT owner FROM queue_items WHERE task_id=?1 AND state='pending' ORDER BY owner",
    )?;
    let owner_rows = statement.query_map([task.to_string()], |row| row.get::<_, String>(0))?;
    let owner_seat_ids = owner_rows
        .map(|row| parse_id::<SeatId>(&row?))
        .collect::<Result<Vec<SeatId>, StoreError>>()?;
    Ok(PendingWorkObligations {
        count: usize::try_from(count)
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        owner_seat_ids,
    })
}
