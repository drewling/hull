use hull_core::CommandId;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{StoreError, parse_id};

pub(super) fn replay_receipt<T: DeserializeOwned>(
    connection: &Connection,
    command_id: CommandId,
) -> Result<Option<T>, StoreError> {
    let receipt: Option<String> = connection
        .query_row(
            "SELECT receipt_json FROM receipts WHERE command_id=?1",
            [command_id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    receipt
        .map(|receipt| serde_json::from_str(&receipt))
        .transpose()
        .map_err(StoreError::from)
}

pub(super) fn save_receipt<T: Serialize>(
    transaction: &Transaction<'_>,
    receipt: &T,
) -> Result<(), StoreError> {
    let value = serde_json::to_value(receipt)?;
    let command = value
        .get("command_id")
        .and_then(serde_json::Value::as_str)
        .ok_or(StoreError::MalformedRecord)?;
    let command_id: CommandId = parse_id(command)?;
    transaction.execute(
        "INSERT INTO receipts(command_id,receipt_json) VALUES(?1,?2)",
        params![command_id.to_string(), serde_json::to_string(receipt)?],
    )?;
    Ok(())
}
