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
        "note": "Saved IDs only. Nothing was run. A missing checkpoint receipt does not prove the provider was not called; /compact-retry COMMAND_ID may make another provider call and incur another charge.",
    }))
}

pub(super) async fn start(
    runtime: &Runtime,
    input: CompactContextInput,
    acquired_holder: Option<String>,
) -> Result<Value, CliError> {
    let project = input.project;
    let owner = input.owner;
    let result = async {
        let context = DecisionReadContext::for_local_user(vec![project])?;
        runtime.remember_compact_request(&context, &input).await?;
        dispatch(runtime, input).await
    }
    .await;
    if let Some(holder) = acquired_holder.as_deref() {
        release_owner(runtime, project, owner, holder).await;
    }
    result
}

pub(super) async fn retry(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    command: CommandId,
) -> Result<Value, CliError> {
    let context = DecisionReadContext::for_local_user(vec![project])?;
    let mut input = runtime
        .recover_compact_request(&context, project, seat, command, CancellationToken::new())
        .await?;
    let (owner, holder) = super::seat_send::acquire_compact_owner(
        runtime,
        project,
        seat,
        command,
        hull_core::Timestamp::now(),
    )
    .await?;
    input.owner = owner;
    let result = dispatch(runtime, input).await;
    release_owner(runtime, project, owner, &holder).await;
    result
}

async fn release_owner(
    runtime: &Runtime,
    project: ProjectId,
    owner: hull_core::OwnerFence,
    holder: &str,
) {
    if let Err(error) = runtime
        .release_owner(project, owner, holder.to_owned())
        .await
    {
        tracing::debug!(%error, %project, %holder, "could not release CLI compaction owner lease");
    }
}

pub(super) fn owner_holder(command: CommandId) -> String {
    format!("cli-compact-{command}")
}

async fn dispatch(runtime: &Runtime, input: CompactContextInput) -> Result<Value, CliError> {
    let command = input.command_id;
    let seat = input.seat;
    let receipt = runtime.compact_context(input).await.map_err(|error| {
        CliError(format!(
            "Conversation compaction did not return a checkpoint receipt: {error}. Saved command: {command}. No receipt does not prove the provider was not called. Retrying /compact-retry {command} may make another provider call and incur another charge; retry only if repeating that call is acceptable. Use /compact for a new request."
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
