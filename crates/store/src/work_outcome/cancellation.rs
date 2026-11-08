use super::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, CommitReceipt, DomainEvent, ProjectId,
    QueueItemId, RunId, SeatId, Store, StoreError, TaskId, Timestamp, append_event,
    increment_work_revision, next_aggregate_version, parse_id, timestamp_text,
    validate_evidence_obligation, validate_run_attempt_owner, validate_work_revision, work_scope,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

struct WorkCancellationDeclaration {
    command_id: CommandId,
    task: TaskId,
    item: QueueItemId,
    run: RunId,
    attempt: AttemptId,
    expected_work_revision: u64,
    owner: SeatId,
    reason: String,
    evidence: Vec<ArtifactRef>,
}

impl Store {
    /// Records an owner-attributed cancellation declaration for active work.
    ///
    /// The declaration is an attributed work outcome only. It leaves queue obligations and effect
    /// records unchanged and does not stop generation, kill a provider, roll back work, or settle
    /// effects. Runtime owns any separate generation-stop behavior.
    ///
    /// Selected evidence references must already be attached to this exact obligation. Runtime is
    /// responsible for verifying referenced bytes and hashes before calling this Store boundary.
    ///
    /// # Errors
    /// Returns an error when the run, attempt, owner, revision, obligation, evidence, or
    /// reason is invalid, or when persistence fails.
    #[allow(clippy::too_many_arguments)]
    pub fn declare_work_cancelled(
        &self,
        command_id: CommandId,
        task: TaskId,
        item: QueueItemId,
        run: RunId,
        attempt: AttemptId,
        expected_work_revision: u64,
        owner: SeatId,
        reason: String,
        evidence: Vec<ArtifactRef>,
    ) -> Result<CommitReceipt, StoreError> {
        super::validate_result(&reason, &evidence)?;
        let declaration = WorkCancellationDeclaration {
            command_id,
            task,
            item,
            run,
            attempt,
            expected_work_revision,
            owner,
            reason,
            evidence,
        };
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let scope = work_scope(&transaction, declaration.task)?;
            let project = scope.project();
            validate_declaration(&transaction, &declaration, project)?;
            let receipt = persist_declaration(&transaction, declaration, &scope)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

fn validate_declaration(
    transaction: &Transaction<'_>,
    declaration: &WorkCancellationDeclaration,
    project: ProjectId,
) -> Result<(), StoreError> {
    validate_work_revision(
        transaction,
        declaration.task,
        declaration.expected_work_revision,
    )?;
    let (run_project, handed_off) = validate_run_attempt_owner(
        transaction,
        declaration.run,
        declaration.attempt,
        declaration.owner,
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
        declaration.owner,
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
    scope: &hull_core::Scope,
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
            serde_json::to_string(&Actor::Seat(declaration.owner))?,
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
        Actor::Seat(declaration.owner),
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
    Ok(receipt)
}
