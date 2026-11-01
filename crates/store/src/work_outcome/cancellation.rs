use super::replay::{declaration_event, declaration_receipt};
use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, CommitReceipt, DomainEvent, OwnerFence,
    ProjectId, ProjectOperationRef, QueueItemId, RunId, Store, StoreError, TaskId, Timestamp,
    append_event, increment_work_revision, next_aggregate_version, parse_id, payload_hash,
    replay_receipt, save_receipt, timestamp_text, validate_evidence_obligation, validate_fence,
    validate_run_attempt_fence, validate_work_revision, work_scope,
};
use hull_core::{EventEnvelope, Scope};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;

#[derive(Serialize)]
struct WorkCancellationPayload<'a> {
    task: TaskId,
    item: QueueItemId,
    run: RunId,
    attempt: AttemptId,
    expected_work_revision: u64,
    fence: OwnerFence,
    reason: &'a str,
    evidence: &'a [ArtifactRef],
}

struct WorkCancellationDeclaration {
    command_id: CommandId,
    task: TaskId,
    item: QueueItemId,
    run: RunId,
    attempt: AttemptId,
    expected_work_revision: u64,
    fence: OwnerFence,
    reason: String,
    evidence: Vec<ArtifactRef>,
}

/// Trusted caller identity and submitted bytes for an exact cancellation-declaration replay.
#[derive(Clone, Copy)]
pub struct WorkCancellationReplayInput<'a> {
    pub command_id: CommandId,
    pub scope: &'a Scope,
    pub task: TaskId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub fence: OwnerFence,
    pub reason: &'a str,
    pub evidence: &'a [ArtifactRef],
}

impl Store {
    /// Records an owner-fenced cancellation declaration for active work.
    ///
    /// The declaration is an attributed work outcome only. It leaves queue obligations and effect
    /// records unchanged and does not stop generation, kill a provider, roll back work, or settle
    /// effects. Runtime owns any separate generation-stop behavior.
    ///
    /// Selected evidence references must already be attached to this exact obligation. Runtime is
    /// responsible for verifying referenced bytes and hashes before calling this Store boundary.
    ///
    /// # Errors
    /// Returns an error when the run, attempt, owner fence, revision, obligation, evidence, or
    /// reason is invalid, or when persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn declare_work_cancelled_with_permit(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        run: RunId,
        attempt: AttemptId,
        expected_work_revision: u64,
        fence: OwnerFence,
        reason: String,
        evidence: Vec<ArtifactRef>,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        super::validate_result(&reason, &evidence)?;
        let declaration = WorkCancellationDeclaration {
            command_id,
            task,
            item,
            run,
            attempt,
            expected_work_revision,
            fence,
            reason,
            evidence,
        };
        let payload_hash = payload_hash(
            "declare_work_cancelled_v1",
            &WorkCancellationPayload {
                task: declaration.task,
                item: declaration.item,
                run: declaration.run,
                attempt: declaration.attempt,
                expected_work_revision: declaration.expected_work_revision,
                fence: declaration.fence,
                reason: &declaration.reason,
                evidence: &declaration.evidence,
            },
        )?;
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let scope = work_scope(&transaction, declaration.task)?;
            if scope.project() != project {
                return Err(StoreError::InvalidOperationPermit);
            }
            if let Some(receipt) =
                replay_receipt(&transaction, declaration.command_id, &payload_hash)?
            {
                return Ok(receipt);
            }
            validate_declaration(&transaction, &declaration, project)?;
            let receipt = persist_declaration(&transaction, declaration, &scope, &payload_hash)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Returns an exact cancellation-declaration receipt without consulting mutable work state.
    ///
    /// # Errors
    /// Returns a payload conflict for changed caller or submitted content, and fails closed on
    /// missing, malformed, or inconsistent persisted receipt/event bindings.
    pub fn replay_work_cancellation(
        &self,
        input: WorkCancellationReplayInput<'_>,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        super::validate_result(input.reason, input.evidence)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            let Some(receipt) = declaration_receipt(&transaction, input.command_id)? else {
                return Ok(None);
            };
            if receipt.first_cursor != receipt.last_cursor {
                return Err(StoreError::MalformedRecord);
            }
            let event = declaration_event(&transaction, &receipt)?;
            let payload = matched_payload(&input, &receipt, &event)?;
            let hash = payload_hash("declare_work_cancelled_v1", &payload)?;
            let result = replay_receipt(&transaction, input.command_id, &hash)?;
            transaction.commit()?;
            Ok(result)
        })
    }
}

fn validate_declaration(
    transaction: &Transaction<'_>,
    declaration: &WorkCancellationDeclaration,
    project: ProjectId,
) -> Result<(), StoreError> {
    validate_fence(transaction, declaration.fence)?;
    validate_work_revision(
        transaction,
        declaration.task,
        declaration.expected_work_revision,
    )?;
    let (run_project, handed_off) = validate_run_attempt_fence(
        transaction,
        declaration.run,
        declaration.attempt,
        declaration.fence,
    )?;
    if handed_off {
        return Err(StoreError::WrongOwner);
    }
    if project != run_project {
        return Err(StoreError::ProjectNotFound);
    }
    validate_evidence_obligation(
        transaction,
        declaration.task,
        declaration.item,
        declaration.fence,
    )?;
    let source: Option<(String, String, String, String)> = transaction
        .query_row(
            "SELECT task_id,source_queue_item_id,current_attempt_id,state FROM runs WHERE id=?1",
            [declaration.run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((source_task, source_item, current_attempt, run_state)) = source else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<TaskId>(&source_task)? != declaration.task
        || source_item != declaration.item.to_string()
        || current_attempt != declaration.attempt.to_string()
        || run_state != "running"
    {
        return Err(StoreError::WrongOwner);
    }
    let pending_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM queue_items WHERE task_id=?1 AND state='pending'",
        [declaration.task.to_string()],
        |row| row.get(0),
    )?;
    if pending_count != 1 {
        return Err(StoreError::WorkIncomplete);
    }
    let already_declared: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_outcomes WHERE task_id=?1)
            OR EXISTS(SELECT 1 FROM work_cancellations WHERE task_id=?1)",
        [declaration.task.to_string()],
        |row| row.get(0),
    )?;
    if already_declared {
        return Err(StoreError::InvalidTransition);
    }
    for reference in &declaration.evidence {
        let encoded = serde_json::to_string(reference)?;
        let attached: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_evidence WHERE task_id=?1 AND item_id=?2 AND json(artifact_json)=json(?3))",
            params![declaration.task.to_string(), declaration.item.to_string(), encoded],
            |row| row.get(0),
        )?;
        if !attached {
            return Err(StoreError::WorkEvidenceMismatch);
        }
    }
    Ok(())
}

fn persist_declaration(
    transaction: &Transaction<'_>,
    declaration: WorkCancellationDeclaration,
    scope: &Scope,
    payload_hash: &hull_core::ContentHash,
) -> Result<CommitReceipt, StoreError> {
    let revision = increment_work_revision(
        transaction,
        declaration.task,
        declaration.expected_work_revision,
    )?;
    let declared_at = Timestamp::now();
    transaction.execute(
        "INSERT INTO work_cancellations(task_id,source_item_id,source_run_id,source_attempt_id,revision,reason,actor_json,declared_at,evidence_json) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            declaration.task.to_string(),
            declaration.item.to_string(),
            declaration.run.to_string(),
            declaration.attempt.to_string(),
            i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            declaration.reason,
            serde_json::to_string(&Actor::Seat(declaration.fence.seat))?,
            timestamp_text(declared_at),
            serde_json::to_string(&declaration.evidence)?,
        ],
    )?;
    let cursor = append_event(
        transaction,
        scope,
        AggregateId::Task(declaration.task),
        next_aggregate_version(transaction, "task", &declaration.task.to_string())?,
        declaration.command_id,
        Actor::Seat(declaration.fence.seat),
        DomainEvent::WorkCancellationDeclared {
            task: declaration.task,
            item: declaration.item,
            run: declaration.run,
            attempt: declaration.attempt,
            revision,
            reason: declaration.reason,
            evidence: declaration.evidence,
        },
    )?;
    let receipt = CommitReceipt {
        command_id: declaration.command_id,
        first_cursor: Some(cursor),
        last_cursor: Some(cursor),
        task: Some(declaration.task),
        queue_item: Some(declaration.item),
    };
    save_receipt(transaction, payload_hash, &receipt)?;
    Ok(receipt)
}

fn matched_payload<'a>(
    input: &'a WorkCancellationReplayInput<'a>,
    receipt: &CommitReceipt,
    event: &EventEnvelope,
) -> Result<WorkCancellationPayload<'a>, StoreError> {
    let DomainEvent::WorkCancellationDeclared {
        task,
        item,
        run,
        attempt,
        revision,
        reason,
        evidence,
    } = &event.event
    else {
        return Err(StoreError::CommandPayloadConflict);
    };
    if event.scope.project_scope() != Some(input.scope)
        || event.aggregate != AggregateId::Task(input.task)
        || event.actor != Actor::Seat(input.fence.seat)
        || *task != input.task
        || *run != input.run
        || *attempt != input.attempt
        || receipt.task != Some(*task)
        || receipt.queue_item != Some(*item)
        || reason != input.reason
        || evidence != input.evidence
    {
        return Err(StoreError::CommandPayloadConflict);
    }
    let expected_work_revision = revision.checked_sub(1).ok_or(StoreError::MalformedRecord)?;
    Ok(WorkCancellationPayload {
        task: *task,
        item: *item,
        run: *run,
        attempt: *attempt,
        expected_work_revision,
        fence: input.fence,
        reason: input.reason,
        evidence: input.evidence,
    })
}
