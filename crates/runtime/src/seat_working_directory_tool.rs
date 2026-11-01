use crate::{Runtime, RuntimeError, StoreError};
use hull_core::{
    AttemptId, CommandId, ContentBlock, ProjectId, ProjectRelativePath, RunContext, ToolCall,
    ToolOutcome,
};
use hull_store::{
    ProjectOperationRef, SeatWorkingDirectoryReceipt, SetSeatWorkingDirectoryForRunInput,
};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetWorkingDirectoryArguments {
    path: Option<String>,
    expected_revision: u64,
}

pub(crate) async fn set_working_directory(
    runtime: &Runtime,
    project: ProjectId,
    root: PathBuf,
    context: &RunContext,
    attempt: AttemptId,
    call: &ToolCall,
    cancellation: CancellationToken,
    operation: ProjectOperationRef,
) -> ToolOutcome {
    let Ok(arguments) =
        serde_json::from_value::<SetWorkingDirectoryArguments>(call.arguments().clone())
    else {
        return error(
            "invalid_working_directory_arguments",
            "working-directory arguments are invalid",
        );
    };
    let path = match arguments.path {
        Some(path) => match ProjectRelativePath::new(path) {
            Ok(path) => Some(path),
            Err(_) => {
                return error(
                    "invalid_working_directory_path",
                    "path must be a non-empty project-relative directory",
                );
            }
        },
        None => None,
    };

    let input = SetSeatWorkingDirectoryForRunInput {
        command_id: CommandId::from_uuid(call.id().as_uuid()),
        run: context.run,
        attempt,
        fence: context.owner,
        expected_revision: arguments.expected_revision,
        path,
    };

    // Exact replays return their original result before consulting the mutable filesystem.
    let replay_input = input.clone();
    let replay_operation = operation.clone();
    match runtime
        .store_call(move |store| {
            store.replay_seat_working_directory_for_run(&replay_input, &replay_operation)
        })
        .await
    {
        Ok(Some(receipt)) => return success(receipt),
        Ok(None) => {}
        Err(error) => return store_error(error),
    }

    if cancellation.is_cancelled() {
        return error(
            "working_directory_update_cancelled",
            "the working-directory update was cancelled before saving",
        );
    }
    if let Err(reason) = validate_directory(&root, input.path.as_ref()).await {
        return error("invalid_working_directory", &reason);
    }
    if cancellation.is_cancelled() {
        return error(
            "working_directory_update_cancelled",
            "the working-directory update was cancelled before saving",
        );
    }

    match runtime
        .store_call(move |store| store.set_seat_working_directory_for_run(input, &operation))
        .await
    {
        Ok(receipt) => success(receipt),
        Err(error) => store_error(error),
    }
}

async fn validate_directory(
    root: &Path,
    relative: Option<&ProjectRelativePath>,
) -> Result<(), String> {
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|_| "the project root is unavailable".to_owned())?;
    if !canonical_root.is_dir() {
        return Err("the project root is not a directory".to_owned());
    }
    let Some(relative) = relative else {
        return Ok(());
    };
    let candidate = tokio::fs::canonicalize(canonical_root.join(relative.as_str()))
        .await
        .map_err(|_| "the requested project directory does not exist".to_owned())?;
    if !candidate.starts_with(&canonical_root) {
        return Err("the requested path resolves outside the project root".to_owned());
    }
    if !candidate.is_dir() {
        return Err("the requested project path is not a directory".to_owned());
    }
    Ok(())
}

fn success(receipt: SeatWorkingDirectoryReceipt) -> ToolOutcome {
    let saved = receipt.working_directory;
    let path = saved
        .path
        .as_ref()
        .map_or_else(|| "project root".to_owned(), |path| path.to_string());
    ToolOutcome::Success {
        content: vec![ContentBlock::Text {
            text: format!(
                "Working directory set to {path} (CWD revision {}).",
                saved.revision
            ),
        }],
    }
}

fn error(code: &str, message: &str) -> ToolOutcome {
    ToolOutcome::Error {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn store_error(store_error: RuntimeError) -> ToolOutcome {
    match store_error {
        RuntimeError::Store(StoreError::RevisionConflict) => error(
            "working_directory_revision_conflict",
            "the working-directory preference changed; use the current CWD revision and retry",
        ),
        RuntimeError::Store(StoreError::CommandPayloadConflict) => error(
            "working_directory_command_conflict",
            "this command ID was already used with different working-directory arguments",
        ),
        RuntimeError::Store(
            StoreError::InvalidOperationPermit
            | StoreError::WrongOwner
            | StoreError::StaleFence
            | StoreError::RunNotFound
            | StoreError::AttemptNotFound
            | StoreError::InvalidTransition,
        ) => error(
            "working_directory_not_authorized",
            "not authorized to update this working directory",
        ),
        _ => uncertain(),
    }
}

fn uncertain() -> ToolOutcome {
    ToolOutcome::Unknown {
        reason:
            "working-directory update may have completed; inspect the current CWD before retrying"
                .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::validate_directory;
    use hull_core::ProjectRelativePath;
    use tempfile::TempDir;

    #[tokio::test]
    async fn working_directory_requires_an_existing_directory_inside_the_canonical_root() {
        let directory = TempDir::new().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir_all(root.join("apps/api")).unwrap();
        std::fs::create_dir_all(directory.path().join("outside")).unwrap();
        let root = tokio::fs::canonicalize(root).await.unwrap();
        let nested = ProjectRelativePath::new("apps/api").unwrap();
        assert!(validate_directory(&root, Some(&nested)).await.is_ok());
        assert!(validate_directory(&root, None).await.is_ok());
        let missing = ProjectRelativePath::new("missing").unwrap();
        assert!(validate_directory(&root, Some(&missing)).await.is_err());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(directory.path().join("outside"), root.join("escape"))
                .unwrap();
            let escape = ProjectRelativePath::new("escape").unwrap();
            assert!(validate_directory(&root, Some(&escape)).await.is_err());
        }
    }
}
