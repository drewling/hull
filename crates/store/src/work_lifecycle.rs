use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, DomainEvent,
    MAX_PROJECT_ROSTER_LIMIT, ProjectId, QueueItemId, Scope, SeatId, Store, StoreError, TaskId,
    Timestamp, WorkSnapshot, append_event, increment_work_revision, insert_work_evidence,
    load_work_artifacts, next_aggregate_version, parse_id, timestamp_text,
    validate_evidence_obligation, validate_work_not_cancelled, validate_work_revision, work_scope,
    work_snapshot,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Changes the blocker on one active task with task-version compare-and-swap.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid owner, task, or task version.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Blocker updates are submitted as one owned Store command."
    )]
    pub fn set_task_blocked(
        &self,
        command_id: CommandId,
        task: TaskId,
        expected_task_version: u64,
        owner: SeatId,
        reason: Option<String>,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, String, String, String, i64, Option<String>)> = transaction
                .query_row(
                    "SELECT project_id,id,owner,state,version,blocked_reason FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, state, version, old_reason)) = row else {
                return Err(StoreError::WorkObligationNotFound);
            };
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != owner {
                return Err(StoreError::WrongOwner);
            }
            if state != "pending" {
                return Err(StoreError::TaskNotFound);
            }
            let current_version = u64::try_from(version).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if current_version != expected_task_version {
                return Err(StoreError::RevisionConflict);
            }
            let project = parse_id::<ProjectId>(&project_text)?;
            let scope = work_scope(&transaction, task)?;
            if scope.project() != project {
                return Err(StoreError::ProjectNotFound);
            }
            let mut last_cursor = None;
            if old_reason != reason {
                transaction.execute(
                    "UPDATE tasks SET blocked_reason=?2,blocked_event_cursor=CASE WHEN ?2 IS NULL THEN NULL ELSE blocked_event_cursor END,version=version+1 WHERE id=?1 AND version=?3",
                    params![task.to_string(), reason, version],
                )?;
                let aggregate_version =
                    next_aggregate_version(&transaction, "task", &task.to_string())?;
                let event = match reason {
                    Some(ref reason) => DomainEvent::TaskBlocked {
                        task,
                        reason: reason.clone(),
                    },
                    None => DomainEvent::TaskUnblocked { task },
                };
                let cursor = append_event(
                    &transaction,
                    &scope,
                    AggregateId::Task(task),
                    aggregate_version,
                    command_id,
                    Actor::Seat(owner),
                    event,
                )?;
                if reason.is_some() {
                    transaction.execute(
                        "UPDATE tasks SET blocked_event_cursor=?2 WHERE id=?1",
                        params![
                            task.to_string(),
                            i64::try_from(cursor.get())
                                .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                        ],
                    )?;
                }
                last_cursor = Some(cursor);
            }
            let receipt = CommitReceipt {
                last_cursor,
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Attaches final evidence and completes its active obligation in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the work revision, owner, obligation, or evidence is invalid.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Completion evidence is submitted as one owned Store command and committed atomically."
    )]
    pub fn complete_work_with_evidence(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        owner: SeatId,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if evidence.is_empty() {
                return Err(StoreError::WorkEvidenceMismatch);
            }
            validate_work_revision(&transaction, task, expected_work_revision)?;
            validate_work_not_cancelled(&transaction, task)?;
            validate_evidence_obligation(&transaction, task, item, owner)?;
            let scope = work_scope(&transaction, task)?;
            for artifact in &evidence {
                insert_work_evidence(
                    &transaction,
                    &scope,
                    command_id,
                    task,
                    item,
                    artifact,
                    Actor::Seat(owner),
                )?;
            }
            increment_work_revision(&transaction, task, expected_work_revision)?;
            let changed = transaction.execute(
                "UPDATE tasks SET state='completed',version=version+1 WHERE item_id=?1 AND id=?2 AND owner=?3 AND state='pending' AND blocked_reason IS NULL",
                params![item.to_string(), task.to_string(), owner.to_string()],
            )?;
            if changed != 1 {
                return Err(StoreError::QueueItemNotActive);
            }
            let close_cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                next_aggregate_version(&transaction, "task", &task.to_string())?,
                command_id,
                Actor::Seat(owner),
                DomainEvent::TaskCompleted { task },
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(close_cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads one coherent, bounded W2a work snapshot and event cursor.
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
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let snapshot = work_snapshot::load(&transaction, project, task, limit)?;
            transaction.commit()?;
            Ok(snapshot)
        })
    }

    /// Pins an explicitly authored, hash-addressed execution input to a task.
    ///
    /// Runtime verifies the artifact bytes and schema before calling this transaction. The pin
    /// itself is immutable for this revision and is replaced only by an expected-revision update.
    ///
    /// # Errors
    /// Returns an error if the actor is not the user, the task/project or work intent is missing,
    /// the expected revision is stale, or persistence fails.
    pub fn set_work_execution_input(
        &self,
        command_id: CommandId,
        project: ProjectId,
        task: TaskId,
        actor: Actor,
        expected_revision: u64,
        artifact: ArtifactRef,
    ) -> Result<CommitReceipt, StoreError> {
        if actor != Actor::User {
            return Err(StoreError::WorkExecutionInputNotAuthorized);
        }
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
                return Err(StoreError::TaskNotFound);
            };
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            if !has_work_intent {
                return Err(StoreError::WorkNotFound);
            }
            let current: Option<i64> = transaction
                .query_row(
                    "SELECT execution_input_revision FROM tasks WHERE id=?1 AND project_id=?2 AND execution_input_json IS NOT NULL",
                    params![task.to_string(), project.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let current_revision = current
                .map(|revision| u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source)))
                .transpose()?
                .unwrap_or(0);
            if current_revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let revision = current_revision.checked_add(1).ok_or(StoreError::MalformedRecord)?;
            let artifact_json = serde_json::to_string(&artifact)?;
            transaction.execute(
                "UPDATE tasks SET execution_input_revision=?3,execution_input_json=?4 WHERE id=?1 AND project_id=?2",
                params![
                    task.to_string(),
                    project.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    artifact_json,
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                next_aggregate_version(&transaction, "task", &task.to_string())?,
                command_id,
                actor,
                DomainEvent::WorkExecutionInputPinned {
                    task,
                    revision,
                    artifact,
                },
            )?;
            let receipt = CommitReceipt {
                last_cursor: Some(cursor),
            };
            transaction.commit()?;
            Ok(receipt)
        })
    }
}
