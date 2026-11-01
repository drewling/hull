//! Exact replay binds the immutable declaration before consulting mutable work or artifacts.
use super::{WorkOutcomePayload, payload_hash, replay_receipt, validate_result};
use crate::{CommitReceipt, Store, StoreError};
use hull_core::{
    Actor, AggregateId, ArtifactRef, AttemptId, CommandId, DomainEvent, EventEnvelope, OwnerFence,
    RunId, Scope, TaskId,
};
use rusqlite::{Connection, OptionalExtension};

/// Trusted caller identity and submitted bytes for an exact completion replay.
#[derive(Clone, Copy)]
pub struct WorkOutcomeReplayInput<'a> {
    pub command_id: CommandId,
    pub scope: &'a Scope,
    pub task: TaskId,
    pub run: RunId,
    pub attempt: AttemptId,
    pub fence: OwnerFence,
    pub result: &'a str,
    pub evidence: &'a [ArtifactRef],
}

impl Store {
    /// Returns an exact completion receipt without reading current work or artifact state.
    ///
    /// The declaration contract writes its event first and records that cursor in the receipt.
    /// Replay verifies that binding rather than trusting the receipt's ordering alone.
    ///
    /// # Errors
    /// Returns a payload conflict for changed caller or submitted content, and fails closed on
    /// missing, malformed or inconsistent persisted receipt/event bindings.
    pub fn replay_work_outcome(
        &self,
        input: WorkOutcomeReplayInput<'_>,
    ) -> Result<Option<CommitReceipt>, StoreError> {
        validate_result(input.result, input.evidence)?;
        self.with_connection(|connection| {
            let transaction = connection.transaction()?;
            let Some(receipt) = declaration_receipt(&transaction, input.command_id)? else {
                return Ok(None);
            };
            let event = declaration_event(&transaction, &receipt)?;
            let payload = matched_payload(&input, &receipt, &event)?;
            let hash = payload_hash("declare_work_completed_v1", &payload)?;
            let result = replay_receipt(&transaction, input.command_id, &hash)?;
            transaction.commit()?;
            Ok(result)
        })
    }
}

pub(super) fn declaration_receipt(
    connection: &Connection,
    command: CommandId,
) -> Result<Option<CommitReceipt>, StoreError> {
    // Bound decoding even if a persisted row is malformed. No row and an oversized row differ.
    let stored: Option<Option<String>> = connection
        .query_row(
            "SELECT CASE WHEN length(CAST(receipt_json AS BLOB))<=65536 THEN receipt_json END FROM receipts WHERE command_id=?1",
            [command.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    stored
        .map(|json| {
            let receipt: CommitReceipt =
                serde_json::from_str(&json.ok_or(StoreError::MalformedRecord)?)?;
            if receipt.command_id != command {
                return Err(StoreError::CommandPayloadConflict);
            }
            Ok(receipt)
        })
        .transpose()
}

pub(super) fn declaration_event(
    connection: &Connection,
    receipt: &CommitReceipt,
) -> Result<EventEnvelope, StoreError> {
    let cursor = receipt
        .first_cursor
        .ok_or(StoreError::CommandPayloadConflict)?;
    let cursor_value = i64::try_from(cursor.get()).map_err(|_| StoreError::MalformedRecord)?;
    let stored: Option<(Option<String>, Option<String>)> = connection
        .query_row(
            "SELECT project_id,CASE WHEN length(CAST(payload AS BLOB))<=131072 THEN payload END FROM events WHERE cursor=?1",
            [cursor_value],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (project, payload) = stored.ok_or(StoreError::MalformedRecord)?;
    let envelope: EventEnvelope =
        serde_json::from_str(&payload.ok_or(StoreError::MalformedRecord)?)?;
    if envelope.cursor != cursor
        || envelope.correlation != receipt.command_id
        || envelope.scope.project().map(|id| id.to_string()) != project
    {
        return Err(StoreError::MalformedRecord);
    }
    Ok(envelope)
}

fn matched_payload<'a>(
    input: &'a WorkOutcomeReplayInput<'a>,
    receipt: &CommitReceipt,
    event: &EventEnvelope,
) -> Result<WorkOutcomePayload<'a>, StoreError> {
    let DomainEvent::WorkOutcomeDeclared {
        task,
        item,
        run,
        attempt,
        revision,
        result,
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
        || result != input.result
        || evidence != input.evidence
    {
        return Err(StoreError::CommandPayloadConflict);
    }
    let expected_work_revision = revision.checked_sub(1).ok_or(StoreError::MalformedRecord)?;
    Ok(WorkOutcomePayload {
        task: *task,
        item: *item,
        run: *run,
        attempt: *attempt,
        expected_work_revision,
        fence: input.fence,
        result: input.result,
        evidence: input.evidence,
    })
}
