use crate::runtime_error::RuntimeStoreFailure;
use crate::{Runtime, RuntimeError, StoreError, tools::tool_error as error};
use hull_core::{
    AttemptId, ContentBlock, ProjectFolders, ProjectRelativePath, RunContext, ToolCall, ToolOutcome,
};
use hull_store::SetSeatWorkingDirectoryForRunInput;
use serde::Deserialize;
use std::path::Path;
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetWorkingDirectoryArguments {
    path: Option<String>,
}

pub(crate) async fn set_working_directory(
    runtime: &Runtime,
    context: &RunContext,
    attempt: AttemptId,
    call: &ToolCall,
    cancellation: CancellationToken,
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
                    "path must be relative to your checkout, such as `crates/app`, with no leading `/`, `./` or `..`. Use null for the checkout's root.",
                );
            }
        },
        None => None,
    };

    let Some(project) = context.project() else {
        return crate::tools::no_project();
    };
    let input = SetSeatWorkingDirectoryForRunInput {
        project,
        run: context.run,
        attempt,
        owner: context.owner,
        path,
    };

    if cancellation.is_cancelled() {
        return error(
            "working_directory_update_cancelled",
            "the working-directory update was cancelled before saving",
        );
    }
    let folders = match runtime.seat_folders(project, context.owner).await {
        Ok((folders, _)) => folders,
        Err(error) => return store_error(&error),
    };
    if let Err(reason) = validate_directory(&folders, input.path.as_ref()).await {
        return error("invalid_working_directory", &reason);
    }
    if cancellation.is_cancelled() {
        return error(
            "working_directory_update_cancelled",
            "the working-directory update was cancelled before saving",
        );
    }

    match runtime
        .store_change(Some(project), None, move |store| {
            store.set_seat_working_directory_for_run(input)
        })
        .await
    {
        Ok(saved) => {
            drop(
                runtime
                    .inner
                    .changes
                    .send(crate::RuntimeChange::SeatWorkingDirectory {
                        project,
                        seat: context.owner,
                    }),
            );
            let path = saved.path.as_ref().map_or_else(
                || "your checkout's root".to_owned(),
                std::string::ToString::to_string,
            );
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: format!("Working directory set to {path}."),
                }],
            }
        }
        Err(error) => store_error(&error),
    }
}

async fn validate_directory(
    folders: &ProjectFolders,
    relative: Option<&ProjectRelativePath>,
) -> Result<(), String> {
    let root = folders.root();
    let root_to_validate = root.to_path_buf();
    tokio::task::spawn_blocking(move || hull_store::validate_project_root(&root_to_validate))
        .await
        .map_err(|_| "the project root check failed".to_owned())?
        .map_err(|_| "the project root has changed or is unavailable".to_owned())?;
    let Some(relative) = relative else {
        return Ok(());
    };
    let candidate = tokio::fs::canonicalize(folders.resolve(root, Path::new(relative.as_str())))
        .await
        .map_err(|_| "the requested project directory does not exist".to_owned())?;
    if folders.containing(&candidate).is_none() {
        return Err("the requested path resolves outside the project folders".to_owned());
    }
    if !candidate.is_dir() {
        return Err("the requested project path is not a directory".to_owned());
    }
    Ok(())
}

fn store_error(store_error: &RuntimeError) -> ToolOutcome {
    match store_error {
        RuntimeError::Store(RuntimeStoreFailure(
            StoreError::Work(hull_store::WorkErrorKind::WrongOwner)
            | StoreError::Project(hull_store::ProjectErrorKind::NotFound)
            | StoreError::Run(hull_store::RunErrorKind::NotFound)
            | StoreError::Run(hull_store::RunErrorKind::InvalidTransition),
        )) => error(
            "working_directory_not_authorized",
            "not authorized to update this working directory",
        ),
        _ => error("working_directory_update_failed", store_error.to_string()),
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
        let folders = hull_core::ProjectFolders::new(root.clone(), Vec::new());
        let nested = ProjectRelativePath::new("apps/api").unwrap();
        assert!(validate_directory(&folders, Some(&nested)).await.is_ok());
        assert!(validate_directory(&folders, None).await.is_ok());
        let missing = ProjectRelativePath::new("missing").unwrap();
        assert!(validate_directory(&folders, Some(&missing)).await.is_err());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(directory.path().join("outside"), root.join("escape"))
                .unwrap();
            let escape = ProjectRelativePath::new("escape").unwrap();
            assert!(validate_directory(&folders, Some(&escape)).await.is_err());
        }
    }
}
