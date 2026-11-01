use super::{
    Actor, AggregateId, ArtifactRef, CommandId, CommitReceipt, DomainEvent, HandoffQueueRow,
    MAX_PROJECT_ROSTER_LIMIT, OwnerFence, ProjectId, ProjectOperationRef, QueueItemCloseReason,
    QueueItemId, Scope, SeatId, Store, StoreError, TaskId, Timestamp, WakeId, WorkSnapshot,
    append_event, attach_work_evidence_payload_hash, complete_work_with_evidence_payload_hash,
    increment_work_revision, insert_work_evidence, load_work_artifacts, next_aggregate_version,
    parse_id, payload_hash, replay_receipt, save_receipt, task_event_scope, timestamp_text,
    validate_evidence_obligation, validate_fence, validate_handoff_target_membership,
    validate_work_not_cancelled, validate_work_revision, work_scope, work_snapshot,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

fn validate_handoff_evidence(
    transaction: &Transaction<'_>,
    task: TaskId,
    source: QueueItemId,
    context: &hull_core::WorkHandoffContext,
) -> Result<(), StoreError> {
    for reference in &context.evidence {
        let encoded = serde_json::to_string(reference)?;
        let attached: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_evidence WHERE task_id=?1 AND item_id=?2 AND json(artifact_json)=json(?3))",
            params![task.to_string(), source.to_string(), encoded],
            |row| row.get(0),
        )?;
        if !attached {
            return Err(StoreError::InvalidHandoffEvidence);
        }
    }
    Ok(())
}

impl Store {
    /// Resolves the project that owns one queue item without changing admission state.
    ///
    /// Runtime uses this lookup to reconcile a project before submitting a handoff command whose
    /// input is queue-item scoped. The handoff transaction still revalidates the source scope.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::QueueItemNotFound`] when the item does not exist, or a database or
    /// record-decoding error when the lookup cannot be completed.
    pub fn project_for_queue_item(&self, item: QueueItemId) -> Result<ProjectId, StoreError> {
        self.with_connection(|connection| {
            let project_text: Option<String> = connection
                .query_row(
                    "SELECT t.project_id FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [item.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let project_text = project_text.ok_or(StoreError::QueueItemNotFound)?;
            parse_id::<ProjectId>(&project_text)
        })
    }

    /// Changes the blocker on one active work obligation with queue-version compare-and-swap.
    ///
    /// # Errors
    ///
    /// Returns an error for a stale receipt payload, fence, owner, obligation, or queue version.
    #[allow(clippy::needless_pass_by_value)]
    pub fn set_obligation_blocked(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_queue_version: u64,
        fence: OwnerFence,
        reason: Option<String>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "set_obligation_blocked",
            &(task, item, expected_queue_version, fence, &reason),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<(String, String, String, String, i64, Option<String>)> = transaction
                .query_row(
                    "SELECT t.project_id,q.task_id,q.owner,q.state,q.version,q.blocked_reason FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [item.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, state, version, old_reason)) = row else {
                return Err(StoreError::WorkObligationNotFound);
            };
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::WorkObligationNotFound);
            }
            if parse_id::<SeatId>(&owner_text)? != fence.seat {
                return Err(StoreError::WrongOwner);
            }
            if state != "pending" {
                return Err(StoreError::QueueItemNotActive);
            }
            let current_version = u64::try_from(version).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            if current_version != expected_queue_version {
                return Err(StoreError::RevisionConflict);
            }
            let project = parse_id::<ProjectId>(&project_text)?;
            let scope = work_scope(&transaction, task)?;
            if scope.project() != project {
                return Err(StoreError::ProjectNotFound);
            }
            let mut first_cursor = None;
            let mut last_cursor = None;
            if old_reason != reason {
                transaction.execute(
                    "UPDATE queue_items SET blocked_reason=?2,version=version+1 WHERE id=?1 AND version=?3",
                    params![item.to_string(), reason, version],
                )?;
                let aggregate_version = next_aggregate_version(
                    &transaction,
                    "queue_item",
                    &item.to_string(),
                )?;
                let event = match reason {
                    Some(ref reason) => DomainEvent::ObligationBlocked {
                        task,
                        item,
                        reason: reason.clone(),
                    },
                    None => DomainEvent::ObligationUnblocked { task, item },
                };
                let cursor = append_event(
                    &transaction,
                    &scope,
                    AggregateId::QueueItem(item),
                    aggregate_version,
                    command_id,
                    Actor::Seat(fence.seat),
                    event,
                )?;
                first_cursor = Some(cursor);
                last_cursor = Some(cursor);
            }
            let receipt = CommitReceipt {
                command_id,
                first_cursor,
                last_cursor,
                task: Some(task),
                queue_item: Some(item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Looks up an existing exact attach-evidence receipt without checking current work state.
    ///
    /// This is a read-only replay preflight, not authorization to attach evidence. The writer's
    /// transaction remains authoritative and repeats the receipt check before mutation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if the command ID is bound to another
    /// operation or payload, or a database/serialization error occurs.
    pub fn attach_work_evidence_receipt(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        artifact: &ArtifactRef,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let payload_hash =
            attach_work_evidence_payload_hash(task, item, expected_work_revision, fence, artifact)?;
        self.with_connection(|connection| {
            let connection: &Connection = connection;
            replay_receipt(connection, command_id, &payload_hash)
        })
    }

    /// Attaches a verified immutable artifact reference before its obligation is closed.
    ///
    /// # Errors
    ///
    /// Returns an error if work or obligation ownership, revision, or state is invalid.
    #[allow(clippy::needless_pass_by_value)]
    pub fn attach_work_evidence(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        artifact: ArtifactRef,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = attach_work_evidence_payload_hash(
            task,
            item,
            expected_work_revision,
            fence,
            &artifact,
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            validate_work_revision(&transaction, task, expected_work_revision)?;
            validate_evidence_obligation(&transaction, task, item, fence)?;
            let scope = work_scope(&transaction, task)?;
            let cursor = insert_work_evidence(
                &transaction,
                &scope,
                command_id,
                task,
                item,
                &artifact,
                Actor::Seat(fence.seat),
            )?;
            increment_work_revision(&transaction, task, expected_work_revision)?;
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

    /// Looks up an existing exact work-completion receipt without checking current work state.
    ///
    /// This is a read-only replay preflight, not authorization to complete work. The writer's
    /// transaction remains authoritative and repeats the receipt check before mutation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CommandPayloadConflict`] if the command ID is bound to another
    /// operation or payload, or a database/serialization error occurs.
    pub fn work_completion_receipt(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        evidence: &[ArtifactRef],
    ) -> Result<Option<CommitReceipt>, StoreError> {
        let payload_hash = complete_work_with_evidence_payload_hash(
            task,
            item,
            expected_work_revision,
            fence,
            evidence,
        )?;
        self.with_connection(|connection| {
            let connection: &Connection = connection;
            replay_receipt(connection, command_id, &payload_hash)
        })
    }

    /// Attaches final evidence and completes its active obligation in one transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the work revision, owner fence, obligation, or evidence is invalid.
    #[allow(clippy::needless_pass_by_value)]
    pub fn complete_work_with_evidence(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        expected_work_revision: u64,
        fence: OwnerFence,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = complete_work_with_evidence_payload_hash(
            task,
            item,
            expected_work_revision,
            fence,
            &evidence,
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            if evidence.is_empty() {
                return Err(StoreError::WorkEvidenceMismatch);
            }
            validate_work_revision(&transaction, task, expected_work_revision)?;
            validate_work_not_cancelled(&transaction, task)?;
            validate_evidence_obligation(&transaction, task, item, fence)?;
            let scope = work_scope(&transaction, task)?;
            let mut first_cursor = None;
            for artifact in &evidence {
                let cursor = insert_work_evidence(
                    &transaction,
                    &scope,
                    command_id,
                    task,
                    item,
                    artifact,
                    Actor::Seat(fence.seat),
                )?;
                first_cursor.get_or_insert(cursor);
            }
            increment_work_revision(&transaction, task, expected_work_revision)?;
            let changed = transaction.execute(
                "UPDATE queue_items SET state='completed',version=version+1 WHERE id=?1 AND task_id=?2 AND owner=?3 AND state='pending' AND blocked_reason IS NULL",
                params![item.to_string(), task.to_string(), fence.seat.to_string()],
            )?;
            if changed != 1 {
                return Err(StoreError::QueueItemNotActive);
            }
            let queue_event_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &item.to_string(),
            )?;
            let close_cursor = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(item),
                queue_event_version,
                command_id,
                Actor::Seat(fence.seat),
                DomainEvent::QueueItemClosed {
                    task,
                    item,
                    reason: QueueItemCloseReason::Completed,
                    successor: None,
                },
            )?;
            first_cursor.get_or_insert(close_cursor);
            let receipt = CommitReceipt {
                command_id,
                first_cursor,
                last_cursor: Some(close_cursor),
                task: Some(task),
                queue_item: Some(item),
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Records the initiating User's acceptance of completed work at the expected revision.
    ///
    /// # Errors
    ///
    /// Returns an error if the actor is not User, evidence differs, work is incomplete, or the
    /// revision is stale.
    pub fn accept_work(
        &self,
        command_id: CommandId,
        task: TaskId,
        actor: Actor,
        expected_work_revision: u64,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, StoreError> {
        let payload_hash = payload_hash(
            "accept_work",
            &(task, actor, expected_work_revision, &evidence),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if actor != Actor::User {
                return Err(StoreError::WrongOwner);
            }
            if evidence.is_empty() {
                return Err(StoreError::WorkEvidenceMismatch);
            }
            validate_work_revision(&transaction, task, expected_work_revision)?;
            validate_work_not_cancelled(&transaction, task)?;
            let scope = work_scope(&transaction, task)?;
            let last_state: String = transaction
                .query_row(
                    "SELECT state FROM queue_items WHERE task_id=?1 ORDER BY rowid DESC LIMIT 1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(StoreError::WorkObligationNotFound)?;
            let has_pending_obligation: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM queue_items WHERE task_id=?1 AND state='pending')",
                [task.to_string()],
                |row| row.get(0),
            )?;
            if last_state != "completed" || has_pending_obligation {
                return Err(StoreError::WorkIncomplete);
            }
            let attached = load_work_artifacts(&transaction, task)?;
            if attached != evidence {
                return Err(StoreError::WorkEvidenceMismatch);
            }
            let revision = expected_work_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let declared_outcome_revision: Option<i64> = transaction
                .query_row(
                    "SELECT revision FROM work_outcomes WHERE task_id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let outcome_revision = declared_outcome_revision
                .filter(|value| u64::try_from(*value).ok() == Some(expected_work_revision));
            let accepted_at = Timestamp::now();
            transaction.execute(
                "INSERT INTO work_acceptances(task_id,revision,actor_json,accepted_at,evidence_json,outcome_revision) VALUES(?1,?2,?3,?4,?5,?6)",
                params![
                    task.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    serde_json::to_string(&actor)?,
                    timestamp_text(accepted_at),
                    serde_json::to_string(&evidence)?,
                    outcome_revision
                ],
            )?;
            transaction.execute(
                "UPDATE work_intents SET revision=?2 WHERE task_id=?1 AND revision=?3",
                params![
                    task.to_string(),
                    i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                    i64::try_from(expected_work_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?
                ],
            )?;
            let aggregate_version = next_aggregate_version(&transaction, "task", &task.to_string())?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                aggregate_version,
                command_id,
                actor,
                DomainEvent::WorkAccepted {
                    task,
                    revision,
                    evidence,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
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
    /// the expected revision is stale, the command ID conflicts, or persistence fails.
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
        let payload_hash = payload_hash(
            "set_work_execution_input_v1",
            &(project, task, actor, expected_revision, &artifact),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt::<CommitReceipt>(
                &transaction,
                command_id,
                &payload_hash,
            )? {
                return Ok(receipt);
            }
            let task_project: Option<(String, bool)> = transaction
                .query_row(
                    "SELECT t.project_id,EXISTS(SELECT 1 FROM work_intents w WHERE w.task_id=t.id) FROM tasks t WHERE t.id=?1",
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
                    "SELECT revision FROM work_execution_inputs WHERE task_id=?1 AND project_id=?2",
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
                "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json)
                 VALUES(?1,?2,?3,?4)
                 ON CONFLICT(task_id) DO UPDATE SET project_id=excluded.project_id,
                    revision=excluded.revision,artifact_json=excluded.artifact_json",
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
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: Some(task),
                queue_item: None,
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
    /// invalid, the source is not active, recovery has closed admission, or persistence fails.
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
        let payload_hash = payload_hash(
            "handoff",
            &(task, source, successor, from_owner, to_owner, fence),
        )?;
        let (project, replay) = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let scope_row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((project_text, task_text)) = scope_row else {
                return Err(StoreError::QueueItemNotFound);
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            let replay = replay_receipt(&transaction, command_id, &payload_hash)?;
            transaction.commit()?;
            Ok((project, replay))
        })?;
        if let Some(receipt) = replay {
            return Ok(receipt);
        }
        let operation = self.begin_project_operation(project)?;
        let result = self.handoff_with_permit(
            command_id,
            task,
            source,
            successor,
            from_owner,
            to_owner,
            fence,
            &operation.as_ref(),
        );
        let completion = operation.complete_without_generation(self);
        match (result, completion) {
            (Ok(receipt), Ok(())) => Ok(receipt),
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        }
    }

    /// Performs a contextual handoff while acquiring the Store's normal project-operation permit.
    ///
    /// Runtime code that already holds a project operation should use
    /// [`Store::handoff_with_context_and_permit`] instead.
    ///
    /// # Errors
    ///
    /// Returns an error if context or selected evidence is invalid, the source is not active, the
    /// owner fence is invalid, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn handoff_with_context(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
        context: &hull_core::WorkHandoffContext,
    ) -> Result<CommitReceipt, StoreError> {
        context
            .validate()
            .map_err(|_| StoreError::InvalidHandoffContext)?;
        let payload_hash = payload_hash(
            "handoff",
            &(
                task,
                source,
                successor,
                from_owner,
                to_owner,
                fence,
                Some(context),
            ),
        )?;
        let (project, replay) = self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT t.project_id,q.task_id FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((project_text, task_text)) = row else {
                return Err(StoreError::QueueItemNotFound);
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            let replay = replay_receipt(&transaction, command_id, &payload_hash)?;
            transaction.commit()?;
            Ok((project, replay))
        })?;
        if let Some(receipt) = replay {
            return Ok(receipt);
        }
        let operation = self.begin_project_operation(project)?;
        let result = self.handoff_inner(
            command_id,
            task,
            source,
            successor,
            from_owner,
            to_owner,
            fence,
            Some(context),
            &operation.as_ref(),
        );
        let completion = operation.complete_without_generation(self);
        match (result, completion) {
            (Ok(receipt), Ok(())) => Ok(receipt),
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        }
    }

    /// Performs a handoff as a dependent transition of an already admitted project operation.
    ///
    /// Runtime callers should use this form so the same permit spans the surrounding operation.
    /// The compatibility [`Store::handoff`] wrapper acquires its own short permit because its
    /// only side effect is this synchronous transaction.
    ///
    /// # Errors
    ///
    /// Returns an error if the operation is invalid or abandoned, the command conflicts with an
    /// earlier receipt, the fence or owner is invalid, the source is not active, or persistence
    /// fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn handoff_with_permit(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.handoff_inner(
            command_id, task, source, successor, from_owner, to_owner, fence, None, operation,
        )
    }

    /// Performs a fenced handoff and atomically stores bounded context on its successor.
    ///
    /// # Errors
    ///
    /// Returns an error when context is invalid, selected evidence is not attached to the source,
    /// the operation or owner fence is invalid, the source is not active, or persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn handoff_with_context_and_permit(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
        context: &hull_core::WorkHandoffContext,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        context
            .validate()
            .map_err(|_| StoreError::InvalidHandoffContext)?;
        self.handoff_inner(
            command_id,
            task,
            source,
            successor,
            from_owner,
            to_owner,
            fence,
            Some(context),
            operation,
        )
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn handoff_inner(
        &self,
        command_id: CommandId,
        task: TaskId,
        source: QueueItemId,
        successor: QueueItemId,
        from_owner: SeatId,
        to_owner: SeatId,
        fence: OwnerFence,
        context: Option<&hull_core::WorkHandoffContext>,
        operation: &ProjectOperationRef,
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
        let payload_hash = match context {
            Some(context) => payload_hash(
                "handoff",
                &(
                    task,
                    source,
                    successor,
                    from_owner,
                    to_owner,
                    fence,
                    Some(context),
                ),
            )?,
            None => payload_hash(
                "handoff",
                &(task, source, successor, from_owner, to_owner, fence),
            )?,
        };
        let _operation_use = operation.enter(self, operation.project())?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let scope_row: Option<(String, String)> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((project_text, task_text)) = scope_row else {
                return Err(StoreError::QueueItemNotFound);
            };
            let project = parse_id::<ProjectId>(&project_text)?;
            if project != operation.project() {
                return Err(StoreError::InvalidOperationPermit);
            }
            if parse_id::<TaskId>(&task_text)? != task {
                return Err(StoreError::TaskNotFound);
            }
            // Receipt identity is checked before source state so retries remain valid after commit.
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            validate_fence(&transaction, fence)?;
            let row: Option<HandoffQueueRow> = transaction
                .query_row(
                    "SELECT t.project_id, q.task_id, q.owner, q.successor, q.blocked_reason FROM queue_items q JOIN tasks t ON t.id = q.task_id WHERE q.id = ?1 AND q.state = 'pending'",
                    [source.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, old_successor, blocked_reason)) = row else {
                let exists: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM queue_items WHERE id = ?1)",
                    [source.to_string()],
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
            if parse_id::<SeatId>(&owner_text)? != from_owner {
                return Err(StoreError::WrongOwner);
            }
            if old_successor.is_some() {
                return Err(StoreError::QueueItemNotActive);
            }
            if blocked_reason.is_some() {
                return Err(StoreError::WorkBlocked);
            }
            if let Some(context) = context {
                validate_handoff_evidence(&transaction, task, source, context)?;
            }
            validate_handoff_target_membership(&transaction, project, task, to_owner)?;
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
            let context_json = context.as_ref().map(serde_json::to_string).transpose()?;
            transaction.execute(
                "INSERT INTO queue_items(id, task_id, owner, state, predecessor, handoff_context_json) VALUES (?1, ?2, ?3, 'pending', ?4, ?5)",
                params![successor.to_string(), task.to_string(), to_owner.to_string(), source.to_string(), context_json],
            )?;
            let scope = task_event_scope(&transaction, task, project)?;
            let first_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &source.to_string(),
            )?;
            let first = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                first_version,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemClosed { task, item: source, reason: QueueItemCloseReason::HandedOff, successor: Some(successor) },
            )?;
            let second_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &source.to_string(),
            )?;
            append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(source),
                second_version,
                command_id,
                Actor::Seat(from_owner),
                DomainEvent::QueueItemHandedOff {
                    task,
                    source,
                    successor,
                    from_owner,
                    to_owner,
                    context: context.cloned(),
                },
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
            let row: Option<(String, String, String, Option<String>)> = transaction
                .query_row(
                    "SELECT t.project_id,q.task_id,q.owner,q.blocked_reason FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE q.id=?1 AND q.state='pending' AND q.successor IS NULL",
                    [item.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((project_text, task_text, owner_text, blocked_reason)) = row else {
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
            if blocked_reason.is_some() {
                return Err(StoreError::WorkBlocked);
            }
            let scope = task_event_scope(&transaction, task, project)?;
            transaction.execute(
                "UPDATE queue_items SET state=?2,version=version+1 WHERE id=?1 AND state='pending'",
                params![item.to_string(), state],
            )?;
            let aggregate_version = next_aggregate_version(
                &transaction,
                "queue_item",
                &item.to_string(),
            )?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(item),
                aggregate_version,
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
}
