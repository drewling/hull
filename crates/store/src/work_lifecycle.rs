use super::{
    Actor, ArtifactRef, MAX_PROJECT_ROSTER_LIMIT, ProjectId, SeatId, Store, StoreError, TaskId,
    Timestamp, WorkSnapshot, increment_work_revision, parse_id, timestamp_text,
    validate_evidence_obligation, validate_work_not_cancelled, work_snapshot,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Records the user's explicit acceptance of one completed task.
    ///
    /// # Errors
    /// Returns an error when a non-user actor attempts acceptance or the task is incomplete.
    pub fn accept_task(&self, task: TaskId, actor: Actor) -> Result<(), StoreError> {
        if actor != Actor::User {
            return Err(StoreError::Work(crate::WorkErrorKind::NotAuthorized));
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let state: Option<(String, Option<String>)> = transaction
                .query_row(
                    "SELECT state,accepted_at FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((state, accepted_at)) = state else {
                return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
            };
            if state != "completed" {
                return Err(StoreError::Work(crate::WorkErrorKind::Incomplete));
            }
            if accepted_at.is_none() {
                transaction.execute(
                    "UPDATE tasks SET accepted_at=?2 WHERE id=?1",
                    params![task.to_string(), timestamp_text(Timestamp::now())],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Changes the blocker on one active task.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid owner or task.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Blocker updates are submitted as one owned Store command."
    )]
    pub fn set_task_blocked(
        &self,
        task: TaskId,
        owner: SeatId,
        reason: Option<String>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, String, Option<String>)> = transaction
                .query_row(
                    "SELECT owner,state,blocked_reason FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            let Some((owner_text, state, old_reason)) = row else {
                return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
            };
            if parse_id::<SeatId>(&owner_text)? != owner {
                return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
            }
            if state != "pending" {
                return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
            }
            if old_reason != reason {
                transaction.execute(
                    "UPDATE tasks SET blocked_reason=?2 WHERE id=?1",
                    params![task.to_string(), reason],
                )?;
                let activity = if reason.is_some() {
                    crate::work_activity::WorkActivity::Blocked
                } else {
                    crate::work_activity::WorkActivity::Unblocked
                };
                crate::work_activity::append_work_activity(
                    &transaction,
                    task,
                    Actor::Seat(owner),
                    activity,
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    /// Attaches bounded final evidence and completes the task in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the owner, task state, or evidence is invalid.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Completion evidence is submitted as one owned Store command and committed atomically."
    )]
    pub fn complete_work_with_evidence(
        &self,
        task: TaskId,
        owner: SeatId,
        evidence: Vec<ArtifactRef>,
    ) -> Result<(), StoreError> {
        if evidence.is_empty() {
            return Err(StoreError::Work(crate::WorkErrorKind::EvidenceMismatch));
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_work_not_cancelled(&transaction, task)?;
            validate_evidence_obligation(&transaction, task, owner)?;
            super::work_validation::persist_work_evidence(&transaction, task, owner, &evidence)?;
            increment_work_revision(&transaction, task)?;
            transaction.execute(
                "UPDATE tasks SET state='completed' WHERE id=?1",
                [task.to_string()],
            )?;
            crate::work_activity::append_work_activity(
                &transaction,
                task,
                Actor::Seat(owner),
                crate::work_activity::WorkActivity::Completed,
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Reads one coherent, bounded work snapshot.
    ///
    /// # Errors
    ///
    /// Returns `LimitExceeded` instead of a partial snapshot, or a typed missing-work error.
    pub fn work_snapshot(
        &self,
        project: ProjectId,
        task: TaskId,
        limit: usize,
    ) -> Result<WorkSnapshot, StoreError> {
        if limit == 0 || limit > MAX_PROJECT_ROSTER_LIMIT {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let snapshot = work_snapshot::load(&transaction, project, task, limit)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Checks whether source work still needs automatic completion.
    ///
    /// # Errors
    /// Returns an error if the work belongs to another project or cannot be read.
    pub fn work_needs_completion(
        &self,
        project: ProjectId,
        task: TaskId,
        owner: SeatId,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let row: Option<(String, Option<String>, String, bool, bool)> = connection
                .query_row(
                    "SELECT project_id,owner,state,blocked_reason IS NULL,cancellation_revision IS NULL FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((task_project, task_owner, state, unblocked, not_cancelled)) = row else {
                return Ok(false);
            };
            if crate::parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            let task_owner = task_owner.map(|value| crate::parse_id::<SeatId>(&value)).transpose()?;
            let state = crate::parse_task_state(&state).map_err(crate::to_sql_conversion_error)?;
            Ok(task_owner == Some(owner) && state == hull_core::TaskState::Pending && unblocked && not_cancelled)
        })
    }

    /// Pins an explicitly authored, hash-addressed execution input to a task.
    ///
    /// Runtime verifies the artifact bytes and schema before calling this transaction. The pin
    /// itself is immutable for this revision and is replaced only by an expected-revision update.
    ///
    /// # Errors
    /// Returns an error if the task/project or work intent is missing,
    /// the expected revision is stale, or persistence fails.
    pub fn set_work_execution_input(
        &self,
        project: ProjectId,
        task: TaskId,
        expected_revision: u64,
        artifact: &ArtifactRef,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let task_project: Option<(String, bool)> = transaction
                .query_row(
                    "SELECT project_id,outcome IS NOT NULL FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((task_project, has_work_intent)) = task_project else {
                return Err(StoreError::Work(crate::WorkErrorKind::TaskNotFound));
            };
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            if !has_work_intent {
                return Err(StoreError::Work(crate::WorkErrorKind::NotFound));
            }
            let current: Option<i64> = transaction
                .query_row(
                    "SELECT execution_input_revision FROM tasks WHERE id=?1 AND project_id=?2 AND execution_input_json IS NOT NULL",
                    params![task.to_string(), project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let current_revision = current
                .map(|revision| u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source)))
                .transpose()?
                .unwrap_or(0);
            // A user can edit the input while another user action is still saving it.
            if current_revision != expected_revision {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            let revision = current_revision.checked_add(1).ok_or(StoreError::Persistence(crate::PersistenceError::MalformedRecord))?;
            let artifact_json = serde_json::to_string(artifact)?;
            transaction.execute(
                "UPDATE tasks SET execution_input_revision=?3,execution_input_json=?4 WHERE id=?1 AND project_id=?2",
                params![
                    task.to_string(),
                    project.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::Persistence(crate::PersistenceError::MalformedRecord), source))?,
                    artifact_json,
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}
