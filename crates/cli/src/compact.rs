//! Explicit CLI compaction dispatch, never an ordinary seat message.

use super::{CliError, Runtime};
use hull_runtime::{CompactContextInput, RuntimeError};
use serde_json::{Value, json};

pub(super) async fn dispatch(
    runtime: &Runtime,
    input: CompactContextInput,
) -> Result<Value, CliError> {
    let seat = input.seat;
    let covered_messages = runtime
        .compact_context(input)
        .await
        .map_err(|error| match error {
            RuntimeError::NothingToCompact => CliError(error.to_string()),
            error => CliError(format!("Conversation compaction failed: {error}")),
        })?;
    Ok(json!({
        "compacted": true,
        "seat": seat,
        "covered_messages": covered_messages,
    }))
}
