use super::work_snapshot::load_cancellation;
use super::{
    ProjectId, Scope, SeatId, Store, StoreError, TaskId, parse_id, validate_project_exists,
};
use hull_core::{PendingWorkObligations, ProjectActiveWorkCandidate, ProjectActiveWorkPage};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// One bounded tool page; work metadata remains in the same Store snapshot.
pub struct ProjectToolActiveWorkPage {
    pub work: ProjectActiveWorkPage,
    /// Sort key, title-truncation flag and recipient of the caller’s own assignment, in the same order as `work.items`.
    pub item_metadata: Vec<(bool, bool)>,
    pub next_after: Option<(bool, TaskId)>,
}

impl Store {
    /// Reads an active project's bounded work page for any live run owner.
    ///
    /// Run ownership, target activity, and work data share one SQLite snapshot.
    ///
    /// # Errors
    /// Returns an error for invalid run ownership, an archived/missing project, or invalid bounds.
    pub fn project_tool_active_work_page_for_run_owner(
        &self,
        caller: (hull_core::RunId, SeatId),
        project: ProjectId,
        after: Option<(bool, TaskId)>,
        limit: usize,
    ) -> Result<ProjectToolActiveWorkPage, StoreError> {
        self.project_tool_active_work_page_inner(project, after, limit, caller)
    }

    fn project_tool_active_work_page_inner(
        &self,
        project: ProjectId,
        after: Option<(bool, TaskId)>,
        limit: usize,
        caller: (hull_core::RunId, SeatId),
    ) -> Result<ProjectToolActiveWorkPage, StoreError> {
        if !(1..=100).contains(&limit) {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            crate::runs::validate_live_run_owner(&transaction, caller.0, caller.1)?;
            let active: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archived_at IS NULL)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !active {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            let rows = {
                let mut statement = transaction.prepare(
                    "WITH candidates AS (
                        SELECT t.rowid AS row_id,t.id,octet_length(t.title) AS title_bytes,
                            EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running') AS running,
                            (octet_length(t.id) > 64
                             OR COALESCE(octet_length(t.owner),0) > 64
                             OR COALESCE(octet_length(t.mission_id),0) > 64
                             OR COALESCE(octet_length(t.slice_id),0) > 64
                             OR (t.cancellation_revision IS NOT NULL AND (
                                 COALESCE(octet_length(t.cancellation_reason),0) > ?5
                                 OR COALESCE(octet_length(t.cancellation_actor_json),0) > 1024
                                 OR COALESCE(octet_length(t.cancellation_declared_at),0) > 128
                                 OR COALESCE(octet_length(t.cancellation_source_task_id),0) > 64
                                 OR COALESCE(octet_length(t.cancellation_source_run_id),0) > 64
                             ))) AS oversized
                        FROM tasks t WHERE t.project_id=?1
                          AND (EXISTS(SELECT 1 FROM pending_messages p WHERE p.task_id=t.id AND p.claimed_run IS NULL)
                               OR (t.owner IS NOT NULL AND t.state='pending'
                                   AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.task_id=t.id))
                               OR EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running'))
                    ) SELECT row_id,CASE WHEN octet_length(id) <= 64 THEN id END,title_bytes,running,oversized FROM candidates
                    WHERE ?2 IS NULL OR running<?2 OR (running=?2 AND id>?3)
                    ORDER BY running DESC,id ASC LIMIT ?4"
                )?;
                statement.query_map(params![project.to_string(), after.map(|value| value.0), after.map(|value| value.1.to_string()), i64::try_from(limit + 1).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?, i64::try_from(crate::work_snapshot::MAX_SNAPSHOT_OUTCOME_BYTES).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, i64>(2)?, row.get::<_, bool>(3)?, row.get::<_, bool>(4)?))
                })?.collect::<Result<Vec<_>, _>>()?
            };
            let has_more = rows.len() > limit;
            let mut items = Vec::new();
            let mut item_metadata = Vec::new();
            for (row_id, id, title_bytes, running, oversized) in rows.into_iter().take(limit) {
                if oversized { return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded)); }
                let task = parse_id::<TaskId>(&id.ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?)?;
                let (title, title_truncated) = crate::project_completed_work::read_preview(&transaction, row_id, "title", title_bytes, 256)?;
                items.push(ProjectActiveWorkCandidate {
                    task, title,
                    scope: load_scope(&transaction, project, task)?,
                    cancellation: load_cancellation(&transaction, task)?,
                    pending_obligations: Ok(load_pending_obligations(&transaction, task)?),
                });
                item_metadata.push((running, title_truncated));
            }
            let next_after = if has_more { items.last().zip(item_metadata.last()).map(|(item, (running, _))| (*running, item.task)) } else { None };
            transaction.commit()?;
            Ok(ProjectToolActiveWorkPage { work: ProjectActiveWorkPage { project, items, has_more }, item_metadata, next_after })
        })
    }

    /// Reads all project tasks with a pending delivery, an unstarted assignment or a running turn.
    ///
    /// Scope, cancellation, and pending-obligation facts are
    /// read in one SQLite transaction. A task without a persisted `WorkSnapshot` has unavailable
    /// scope rather than an inferred project-only scope. Complete reads set `has_more` to false.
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
            let task_rows = {
                let mut statement = transaction.prepare(
                    "SELECT t.id,t.title
                     FROM tasks t
                     WHERE t.project_id=?1
                       AND (
                         EXISTS(SELECT 1 FROM pending_messages p WHERE p.task_id=t.id AND p.claimed_run IS NULL)
                         OR (t.owner IS NOT NULL AND t.state='pending'
                             AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.task_id=t.id))
                         OR EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running')
                       )
                     ORDER BY
                       EXISTS(SELECT 1 FROM runs r WHERE r.project_id=t.project_id AND r.task_id=t.id AND r.state='running') DESC,
                       t.id ASC",
                )?;
                statement
                    .query_map([project.to_string()], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let mut items = Vec::with_capacity(task_rows.len());
            for (task_text, title) in task_rows {
                let task = parse_id::<TaskId>(&task_text)?;
                let scope = load_scope(&transaction, project, task)?;
                let cancellation = load_cancellation(&transaction, task)?;
                let pending_obligations = load_pending_obligations(&transaction, task)?;
                items.push(ProjectActiveWorkCandidate {
                    task,
                    title,
                    scope,
                    cancellation,
                    pending_obligations: Ok(pending_obligations),
                });
            }
            transaction.commit()?;
            Ok(ProjectActiveWorkPage {
                project,
                items,
                has_more: false,
            })
        })
    }
}

fn load_scope(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    task: TaskId,
) -> Result<Option<Scope>, StoreError> {
    let row: Option<(Option<String>, Option<String>)> = transaction
        .query_row(
            "SELECT mission_id,slice_id FROM tasks WHERE project_id=?1 AND id=?2 AND outcome IS NOT NULL",
            params![project.to_string(), task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((mission_text, slice_text)) = row else {
        return Ok(None);
    };
    let mission = mission_text.map(|value| parse_id(&value)).transpose()?;
    let slice = slice_text.map(|value| parse_id(&value)).transpose()?;
    let scope = Scope::new(project, mission, slice).map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    Ok(Some(scope))
}

fn load_pending_obligations(
    transaction: &rusqlite::Transaction<'_>,
    task: TaskId,
) -> Result<PendingWorkObligations, StoreError> {
    // A new assignment may have a scheduled wake instead of a message. Once started,
    // only undelivered messages count, and a reply belongs to its recipient.
    let mut statement = transaction.prepare(
        "SELECT seat_id, COUNT(*) FROM pending_messages
         WHERE task_id=?1 AND claimed_run IS NULL GROUP BY seat_id
         UNION ALL
         SELECT owner, 1 FROM tasks WHERE id=?1 AND owner IS NOT NULL AND state='pending'
           AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=?1)
           AND NOT EXISTS(SELECT 1 FROM pending_messages WHERE task_id=?1)
         ORDER BY 1",
    )?;
    let mut rows = statement.query([task.to_string()])?;
    let mut count = 0;
    let mut owner_seat_ids = Vec::new();
    while let Some(row) = rows.next()? {
        owner_seat_ids.push(parse_id::<SeatId>(&row.get::<_, String>(0)?)?);
        count += usize::try_from(row.get::<_, i64>(1)?).map_err(|source| {
            StoreError::caused(
                StoreError::Persistence(crate::PersistenceError::MalformedRecord),
                source,
            )
        })?;
    }
    let joined_seat_id: Option<String> = transaction
        .query_row(
            "SELECT run.seat_id FROM pending_messages message
             JOIN runs run ON run.id=message.claimed_run
             WHERE message.task_id=?1 AND message.is_notice=0 AND run.state='running' LIMIT 1",
            [task.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(PendingWorkObligations {
        count,
        owner_seat_ids,
        joined_seat_id: joined_seat_id.as_deref().map(parse_id).transpose()?,
    })
}
