//! Explicit CLI compaction dispatch, never an ordinary seat message.

use super::{CliError, CommandId, ProjectId, Runtime};
use crate::CompactContextInput;
use serde_json::{Value, json};

pub(super) async fn start(
    runtime: &Runtime,
    input: CompactContextInput,
    acquired_holder: Option<String>,
) -> Result<Value, CliError> {
    let project = input.project;
    let owner = input.owner;
    let result = dispatch(runtime, input).await;
    if let Some(holder) = acquired_holder.as_deref() {
        release_owner(runtime, project, owner, holder).await;
    }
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
            "Conversation compaction did not return a checkpoint receipt for {command}: {error}. The provider may have received the request; check the conversation before retrying."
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
