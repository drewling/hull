use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, DomainEvent,
    MAX_PROJECT_ROSTER_LIMIT, MAX_WORK_OUTCOME_EVIDENCE_REFS, ProjectId, Scope, SeatId, Store,
    StoreError, TaskId, Timestamp, WorkEvidenceRecord, WorkSnapshot, append_event,
    increment_work_revision, next_aggregate_version, parse_id, timestamp_text,
    validate_evidence_obligation, validate_work_not_cancelled, work_scope, work_snapshot,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

impl Store {
    /// Records the user's explicit acceptance of one pending task.
    ///
    /// # Errors
    /// Returns an error when a non-user actor attempts acceptance or the task is not pending.
    pub fn accept_task(&self, task: TaskId, actor: Actor) -> Result<(), StoreError> {
        if actor != Actor::User {
            return Err(StoreError::WorkAcceptanceNotAuthorized);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let state: Option<(String, Option<String>)> = transaction
                .query_row(
                    "SELECT state,accepted_at FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((state, accepted_at)) = state else {
                return Err(StoreError::TaskNotFound);
            };
            if state != "pending" {
                return Err(StoreError::TaskNotActive);
            }
            if accepted_at.is_none() {
                transaction.execute(
                    "UPDATE tasks SET accepted_at=?2 WHERE id=?1 AND accepted_at IS NULL AND state='pending'",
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
        command_id: CommandId,
        task: TaskId,
        owner: SeatId,
        reason: Option<String>,
    ) -> Result<CommitReceipt, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, String, String, String, Option<String>)> = transaction
                .query_row(
                    "SELECT project_id,id,owner,state,blocked_reason FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, state, old_reason)) = row else {
                return Err(StoreError::TaskNotFound);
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
            let project = parse_id::<ProjectId>(&project_text)?;
            let scope = work_scope(&transaction, task)?;
            if scope.project() != project {
                return Err(StoreError::ProjectNotFound);
            }
            let mut last_cursor = None;
            if old_reason != reason {
                transaction.execute(
                    "UPDATE tasks SET blocked_reason=?2 WHERE id=?1 AND state='pending'",
                    params![task.to_string(), reason],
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
                last_cursor = Some(cursor);
            }
            let receipt = CommitReceipt { last_cursor };
            transaction.commit()?;
            Ok(receipt)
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
        command_id: CommandId,
        task: TaskId,
        owner: SeatId,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, StoreError> {
        if evidence.is_empty() {
            return Err(StoreError::WorkEvidenceMismatch);
        }
        if evidence.len() > MAX_WORK_OUTCOME_EVIDENCE_REFS {
            return Err(StoreError::WorkEvidenceLimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_work_not_cancelled(&transaction, task)?;
            validate_evidence_obligation(&transaction, task, owner)?;
            let scope = work_scope(&transaction, task)?;
            let evidence_json: String = transaction.query_row(
                "SELECT evidence_json FROM tasks WHERE id=?1",
                [task.to_string()],
                |row| row.get(0),
            )?;
            let mut records: Vec<WorkEvidenceRecord> = serde_json::from_str(&evidence_json)?;
            if records.len() > MAX_WORK_OUTCOME_EVIDENCE_REFS {
                return Err(StoreError::WorkEvidenceLimitExceeded);
            }
            if evidence.len() > MAX_WORK_OUTCOME_EVIDENCE_REFS - records.len() {
                return Err(StoreError::WorkEvidenceLimitExceeded);
            }
            for artifact in &evidence {
                if records.iter().any(|record| record.artifact == *artifact) {
                    return Err(StoreError::WorkEvidenceMismatch);
                }
                records.push(WorkEvidenceRecord {
                    task,
                    artifact: artifact.clone(),
                    actor: Actor::Seat(owner),
                    attached_at: Timestamp::now(),
                });
            }
            if records.len() > MAX_WORK_OUTCOME_EVIDENCE_REFS {
                return Err(StoreError::WorkEvidenceLimitExceeded);
            }
            let evidence_json = serde_json::to_string(&records)?;
            if evidence_json.len() > work_snapshot::MAX_WORK_EVIDENCE_BYTES {
                return Err(StoreError::WorkEvidenceLimitExceeded);
            }
            transaction.execute(
                "UPDATE tasks SET evidence_json=?2 WHERE id=?1",
                params![task.to_string(), evidence_json],
            )?;
            increment_work_revision(&transaction, task)?;
            let changed = transaction.execute(
                "UPDATE tasks SET state='completed' WHERE id=?1 AND owner=?2 AND state='pending' AND blocked_reason IS NULL",
                params![task.to_string(), owner.to_string()],
            )?;
            if changed != 1 {
                return Err(StoreError::TaskNotActive);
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
