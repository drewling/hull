use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, CommitReceipt, DomainEvent, OwnerFence,
    ProjectId, ProjectOperationRef, QueueItemId, RunId, Store, StoreError, TaskId, Timestamp,
    append_event, increment_work_revision, next_aggregate_version, parse_id, payload_hash,
    replay_receipt, save_receipt, timestamp_text, validate_evidence_obligation, validate_fence,
    validate_run_attempt_fence, validate_work_revision, work_scope,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Serialize;

pub const MAX_WORK_OUTCOME_BYTES: usize = 8 * 1024;
pub const MAX_WORK_OUTCOME_EVIDENCE_REFS: usize = 32;
const MAX_WORK_OUTCOME_PAYLOAD_BYTES: usize = 64 * 1024;

#[derive(Serialize)]
struct WorkOutcomePayload<'a> {
    task: TaskId,
    item: QueueItemId,
    run: RunId,
    attempt: AttemptId,
    expected_work_revision: u64,
    fence: OwnerFence,
    result: &'a str,
    evidence: &'a [ArtifactRef],
}

struct WorkOutcomeDeclaration {
    command_id: CommandId,
    task: TaskId,
    item: QueueItemId,
    run: RunId,
    attempt: AttemptId,
    expected_work_revision: u64,
    fence: OwnerFence,
    result: String,
    evidence: Vec<ArtifactRef>,
}

fn validate_result(result: &str, evidence: &[ArtifactRef]) -> Result<(), StoreError> {
    if result.trim().is_empty() || result.contains('\0') || result.len() > MAX_WORK_OUTCOME_BYTES {
        return Err(StoreError::InvalidWorkExecutionInput);
    }
    if evidence.len() > MAX_WORK_OUTCOME_EVIDENCE_REFS
        || evidence
            .iter()
            .enumerate()
            .any(|(index, reference)| evidence[..index].contains(reference))
    {
        return Err(StoreError::WorkEvidenceMismatch);
    }
    let payload = serde_json::to_vec(&(result, evidence))?;
    if payload.len() > MAX_WORK_OUTCOME_PAYLOAD_BYTES {
        return Err(StoreError::LimitExceeded);
    }
    Ok(())
}

impl Store {
    /// Declares a work-level result while atomically closing its final assigned obligation.
    ///
    /// Selected references must already be attached to this exact obligation. Runtime is
    /// responsible for verifying referenced bytes and hashes before calling this Store boundary.
    ///
    /// # Errors
    ///
    /// Returns an error when the run, attempt, owner fence, revision, final obligation, evidence,
    /// or result is invalid, or when persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn declare_work_completed_with_permit(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        run: RunId,
        attempt: AttemptId,
        expected_work_revision: u64,
        fence: OwnerFence,
        result: String,
        evidence: Vec<ArtifactRef>,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        validate_result(&result, &evidence)?;
        let declaration = WorkOutcomeDeclaration {
            command_id,
            task,
            item,
            run,
            attempt,
            expected_work_revision,
            fence,
            result,
            evidence,
        };
        let payload_hash = payload_hash(
            "declare_work_completed_v1",
            &WorkOutcomePayload {
                task: declaration.task,
                item: declaration.item,
                run: declaration.run,
                attempt: declaration.attempt,
                expected_work_revision: declaration.expected_work_revision,
                fence: declaration.fence,
                result: &declaration.result,
                evidence: &declaration.evidence,
            },
        )?;
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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

    /// Looks up an exact task-completion declaration receipt without checking current work state.
    ///
    /// # Errors
    ///
    /// Returns a payload conflict when the command ID was previously used differently, or a
    /// database or serialization error when receipt lookup fails.
    pub fn work_outcome_receipt(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        run: RunId,
        attempt: AttemptId,
        expected_work_revision: u64,
        fence: OwnerFence,
        result: &str,
        evidence: &[ArtifactRef],
    ) -> Result<Option<CommitReceipt>, StoreError> {
        validate_result(result, evidence)?;
        let payload_hash = payload_hash(
            "declare_work_completed_v1",
            &WorkOutcomePayload {
                task,
                item,
                run,
                attempt,
                expected_work_revision,
                fence,
                result,
                evidence,
            },
        )?;
        self.with_connection(|connection| replay_receipt(connection, command_id, &payload_hash))
    }
}

fn validate_declaration(
    transaction: &rusqlite::Transaction<'_>,
    declaration: &WorkOutcomeDeclaration,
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
        "SELECT EXISTS(SELECT 1 FROM work_outcomes WHERE task_id=?1)",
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
    transaction: &rusqlite::Transaction<'_>,
    declaration: WorkOutcomeDeclaration,
    scope: &hull_core::Scope,
    payload_hash: &str,
) -> Result<CommitReceipt, StoreError> {
    let revision = increment_work_revision(
        transaction,
        declaration.task,
        declaration.expected_work_revision,
    )?;
    let declared_at = Timestamp::now();
    transaction.execute(
        "INSERT INTO work_outcomes(task_id,source_item_id,source_run_id,source_attempt_id,revision,result,actor_json,declared_at,evidence_json) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            declaration.task.to_string(),
            declaration.item.to_string(),
            declaration.run.to_string(),
            declaration.attempt.to_string(),
            i64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            declaration.result,
            serde_json::to_string(&Actor::Seat(declaration.fence.seat))?,
            timestamp_text(declared_at),
            serde_json::to_string(&declaration.evidence)?,
        ],
    )?;
    let changed = transaction.execute(
        "UPDATE queue_items SET state='completed',version=version+1 WHERE id=?1 AND task_id=?2 AND owner=?3 AND state='pending' AND blocked_reason IS NULL",
        params![
            declaration.item.to_string(),
            declaration.task.to_string(),
            declaration.fence.seat.to_string()
        ],
    )?;
    if changed != 1 {
        return Err(StoreError::QueueItemNotActive);
    }
    let outcome_cursor = append_event(
        transaction,
        scope,
        AggregateId::Task(declaration.task),
        next_aggregate_version(transaction, "task", &declaration.task.to_string())?,
        declaration.command_id,
        Actor::Seat(declaration.fence.seat),
        DomainEvent::WorkOutcomeDeclared {
            task: declaration.task,
            item: declaration.item,
            run: declaration.run,
            attempt: declaration.attempt,
            revision,
            result: declaration.result,
            evidence: declaration.evidence,
        },
    )?;
    let close_cursor = append_event(
        transaction,
        scope,
        AggregateId::QueueItem(declaration.item),
        next_aggregate_version(transaction, "queue_item", &declaration.item.to_string())?,
        declaration.command_id,
        Actor::Seat(declaration.fence.seat),
        DomainEvent::QueueItemClosed {
            task: declaration.task,
            item: declaration.item,
            reason: hull_core::QueueItemCloseReason::Completed,
            successor: None,
        },
    )?;
    let receipt = CommitReceipt {
        command_id: declaration.command_id,
        first_cursor: Some(outcome_cursor),
        last_cursor: Some(close_cursor),
        task: Some(declaration.task),
        queue_item: Some(declaration.item),
    };
    save_receipt(transaction, payload_hash, &receipt)?;
    Ok(receipt)
}
