use hull_core::{CommandId, ContentHash};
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

pub(super) fn replay_receipt<T: DeserializeOwned>(
    connection: &Connection,
    command_id: CommandId,
    payload_hash: &ContentHash,
) -> Result<Option<T>, StoreError> {
    let stored: Option<(String, String)> = connection
        .query_row(
            "SELECT payload_hash,receipt_json FROM receipts WHERE command_id=?1",
            [command_id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match stored {
        Some((hash, receipt)) if hash == payload_hash.as_str() => {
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
    let value = serde_json::to_value(receipt)?;
    let command = value
        .get("command_id")
        .and_then(serde_json::Value::as_str)
        .ok_or(StoreError::MalformedRecord)?;
    let command_id: CommandId = parse_id(command)?;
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
