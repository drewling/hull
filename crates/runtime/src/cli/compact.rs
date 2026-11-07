//! Explicit CLI compaction dispatch, never an ordinary seat message.

use super::{CliError, CommandId, Runtime};
use crate::CompactContextInput;
use serde_json::{Value, json};

pub(super) async fn start(
    runtime: &Runtime,
    input: CompactContextInput,
) -> Result<Value, CliError> {
    dispatch(runtime, input).await
}

async fn dispatch(runtime: &Runtime, input: CompactContextInput) -> Result<Value, CliError> {
    let command = input.command_id;
    let seat = input.seat;
    let covered_messages = runtime.compact_context(input).await.map_err(|error| {
        CliError(format!(
            "Conversation compaction failed for {command}: {error}. The summary may already be saved. Check the conversation before retrying."
        ))
    })?;
    Ok(json!({
        "compacted": true,
        "command_id": command,
        "seat": seat,
        "covered_messages": covered_messages,
    }))
}
