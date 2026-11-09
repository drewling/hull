use hull_core::CommandId;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::StoreError;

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
    command_id: CommandId,
    receipt: &T,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO receipts(command_id,receipt_json) VALUES(?1,?2)",
        params![command_id.to_string(), serde_json::to_string(receipt)?],
    )?;
    Ok(())
}
