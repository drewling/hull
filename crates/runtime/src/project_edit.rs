use crate::project_mutation::ProjectMutationWriteError;
use crate::{ProjectMutationContext, Runtime, RuntimeError};
use hull_core::{ContentBlock, ContentHash, ProjectRelativePath, SeatId, ToolCall, ToolOutcome};
use std::path::Path;
use tokio_util::sync::CancellationToken;

mod streaming;

pub(super) fn record_read(
    runtime: &Runtime,
    seat: SeatId,
    root: &Path,
    path: &ProjectRelativePath,
    hash: ContentHash,
) {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert((seat, root.join(path.as_str())), hash);
}

pub(super) fn read_hash(
    runtime: &Runtime,
    seat: SeatId,
    root: &Path,
    path: &str,
) -> Option<ContentHash> {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(seat, root.join(path)))
        .cloned()
}

pub(super) fn invalidate_read(runtime: &Runtime, seat: SeatId, root: &Path, path: &str) {
    runtime
        .inner
        .project_file_reads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&(seat, root.join(path)));
}

pub(super) async fn edit(
    runtime: &Runtime,
    root: std::path::PathBuf,
    mutation: &ProjectMutationContext,
    call: &ToolCall,
    cancellation: CancellationToken,
) -> ToolOutcome {
    if cancellation.is_cancelled() {
        return error("outcome_unknown", "edit was admitted but did not start");
    }
    let Some(project) = mutation.run.project() else {
        return super::tools::no_project();
    };
    let Ok(path) = ProjectRelativePath::new(call.arguments()["path"].as_str().unwrap_or_default())
    else {
        return error("invalid_path", "project-relative path is invalid");
    };
    let Some(expected_hash) = read_hash(runtime, mutation.run.owner, &root, path.as_str()) else {
        return error("read_required", "read the project file before editing it");
    };
    let request = streaming::EditRequest {
        expected_hash: expected_hash.clone(),
        old: call.arguments()["old_string"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        new: call.arguments()["new_string"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        replace_all: call.arguments()["replace_all"].as_bool().unwrap_or(false),
    };
    let read_root = root.clone();
    let read_path = path.clone();
    let staging_cancellation = cancellation.clone();
    let (updated, count) = match tokio::task::spawn_blocking(move || {
        streaming::stage(&read_root, &read_path, &request, &staging_cancellation)
    })
    .await
    {
        Ok(Ok(staged)) => staged,
        Ok(Err(outcome)) => return outcome,
        Err(_) => return error("edit_read_failed", "project edit could not be staged"),
    };
    match runtime
        .write_project_file_from_reader_for_turn(
            project,
            root,
            mutation,
            path.clone(),
            Some(expected_hash),
            updated,
            cancellation,
        )
        .await
    {
        Ok(Some(result)) => ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: if result.undo_unavailable {
                    format!(
                        "edited {path} ({count} match{}); undo is unavailable for this tool round because a complete before-image was not retained",
                        if count == 1 { "" } else { "es" }
                    )
                } else {
                    format!(
                        "edited {path} ({count} match{})",
                        if count == 1 { "" } else { "es" }
                    )
                },
            }],
        },
        Ok(None) => error(
            "file_changed",
            "file changed since you read it; read it again",
        ),
        Err(ProjectMutationWriteError::Runtime(RuntimeError::Provider(
            hull_providers::ProviderError::Cancelled,
        ))) => ToolOutcome::Cancelled,
        Err(ProjectMutationWriteError::InvalidPath) => {
            error("edit_failed", "project edit target is no longer valid")
        }
        Err(ProjectMutationWriteError::OutcomeUnknown) => error(
            "outcome_unknown",
            "project file may have changed; read it again before retrying",
        ),
        Err(ProjectMutationWriteError::Io) => {
            error("edit_failed", "edited project file could not be installed")
        }
        Err(ProjectMutationWriteError::Runtime(_)) => {
            error("edit_failed", "project edit could not be installed")
        }
    }
}

pub(super) use crate::tools::tool_error as error;
#[cfg(test)]
mod tests;
