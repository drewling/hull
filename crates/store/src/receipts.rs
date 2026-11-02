use hull_core::{ArtifactRef, CommandId, ContentHash, OwnerFence, QueueItemId, TaskId};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{StoreError, parse_id};

#[derive(Serialize)]
struct CommandPayload<T> {
    kind: &'static str,
    data: T,
}

pub(super) fn payload_hash<T: Serialize>(
    kind: &'static str,
    data: &T,
) -> Result<ContentHash, StoreError> {
    let encoded = serde_json::to_vec(&CommandPayload { kind, data })?;
    Ok(ContentHash::sha256(&encoded))
}

pub(super) fn attach_work_evidence_payload_hash(
    task: TaskId,
    item: QueueItemId,
    expected_work_revision: u64,
    fence: OwnerFence,
    artifact: &ArtifactRef,
) -> Result<ContentHash, StoreError> {
    payload_hash(
        "attach_work_evidence",
        &(task, item, expected_work_revision, fence, artifact),
    )
}

pub(super) fn complete_work_with_evidence_payload_hash(
    task: TaskId,
    item: QueueItemId,
    expected_work_revision: u64,
    fence: OwnerFence,
    evidence: &[ArtifactRef],
) -> Result<ContentHash, StoreError> {
    payload_hash(
        "complete_work_with_evidence",
        &(task, item, expected_work_revision, fence, evidence),
    )
}

pub(super) fn replay_receipt<T: DeserializeOwned>(
    connection: &Connection,
    command_id: CommandId,
    payload_hash: &ContentHash,
) -> Result<Option<T>, StoreError> {
    replay_receipt_with_legacy_hash(connection, command_id, payload_hash, None)
}

pub(super) fn replay_receipt_with_legacy_hash<T: DeserializeOwned>(
    connection: &Connection,
    command_id: CommandId,
    payload_hash: &ContentHash,
    legacy_payload_hash: Option<&ContentHash>,
) -> Result<Option<T>, StoreError> {
    let stored: Option<(String, String)> = connection
        .query_row(
            "SELECT payload_hash,receipt_json FROM receipts WHERE command_id=?1",
            [command_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match stored {
        Some((hash, receipt))
            if hash == payload_hash.as_str()
                || legacy_payload_hash.is_some_and(|legacy| hash == legacy.as_str()) =>
        {
            Ok(Some(serde_json::from_str(&receipt)?))
        }
        Some(_) => Err(StoreError::CommandPayloadConflict),
        None => Ok(None),
    }
}

pub(super) fn save_receipt<T: Serialize>(
    transaction: &Transaction<'_>,
    payload_hash: &ContentHash,
    receipt: &T,
) -> Result<(), StoreError> {
    save_receipt_with_routine_reservation(transaction, payload_hash, receipt, None)
}

pub(super) fn save_routine_receipt<T: Serialize>(
    transaction: &Transaction<'_>,
    payload_hash: &ContentHash,
    receipt: &T,
    operation_id: CommandId,
) -> Result<(), StoreError> {
    save_receipt_with_routine_reservation(transaction, payload_hash, receipt, Some(operation_id))
}

fn save_receipt_with_routine_reservation<T: Serialize>(
    transaction: &Transaction<'_>,
    payload_hash: &ContentHash,
    receipt: &T,
    routine_operation: Option<CommandId>,
) -> Result<(), StoreError> {
    let command_id = receipt_command_id(receipt)?;
    super::routine_send::validate_receipt_command_reservation(
        transaction,
        command_id,
        routine_operation,
    )?;
    transaction.execute(
        "INSERT INTO receipts(command_id,payload_hash,receipt_json) VALUES(?1,?2,?3)",
        params![
            command_id.to_string(),
            payload_hash.as_str(),
            serde_json::to_string(receipt)?
        ],
    )?;
    Ok(())
}

fn receipt_command_id<T: Serialize>(receipt: &T) -> Result<CommandId, StoreError> {
    let value = serde_json::to_value(receipt)?;
    let command = value
        .get("command_id")
        .and_then(serde_json::Value::as_str)
        .ok_or(StoreError::MalformedRecord)?;
    parse_id(command)
}
