//! Explicit compaction dispatch and saved-identity retries, never ordinary seat messages.

use super::{CliError, CommandId, ProjectId, Runtime, SeatId};
use crate::{CompactContextInput, DecisionReadContext};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub(super) async fn saved(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    after: Option<CommandId>,
) -> Result<Value, CliError> {
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let page = runtime
        .saved_compact_requests(&context, project, seat, after)
        .await?;
    Ok(json!({
        "project": project,
        "seat": seat,
        "commands": page.commands,
        "next_after": page.next_after,
        "note": "Saved IDs only. Nothing was run. Explicitly select /compact-retry COMMAND_ID; ordering does not imply retry safety.",
    }))
}

pub(super) async fn start(
    runtime: &Runtime,
    input: CompactContextInput,
) -> Result<Value, CliError> {
    let context = DecisionReadContext::for_local_user(vec![input.project])?;
    runtime.remember_compact_request(&context, &input).await?;
    dispatch(runtime, input).await
}

pub(super) async fn retry(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    command: CommandId,
) -> Result<Value, CliError> {
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let input = runtime
        .recover_compact_request(&context, project, seat, command, CancellationToken::new())
        .await?;
    dispatch(runtime, input).await
}

async fn dispatch(runtime: &Runtime, input: CompactContextInput) -> Result<Value, CliError> {
    let command = input.command_id;
    let seat = input.seat;
    let receipt = runtime.compact_context(input).await.map_err(|error| {
        CliError(format!(
            "Conversation compaction did not return a receipt: {error}. Saved command: {command}. Use /compact-retry {command} to retry this identity, or /compact for a new request."
        ))
    })?;
    Ok(json!({
        "compacted": true,
        "command_id": command,
        "seat": seat,
        "revision": receipt.revision,
        "covered_messages": receipt.covered_message_count,
    }))
}
