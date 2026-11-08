use crate::{MAX_PROJECT_FILE_BYTES, Runtime, RuntimeError};
use hull_core::{
    ContentBlock, ContentHash, ProjectId, ProjectRelativePath, RunContext, ToolCall, ToolOutcome,
};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use tokio::task::JoinError;
use tokio_util::sync::CancellationToken;

mod open;
mod paging;
pub(crate) use open::open as open_project_file;
pub(crate) use open::{ReviewFileOpenFailure, open_for_review as open_project_file_for_review};

impl Runtime {
    pub(super) async fn project_file_read(
        &self,
        project: ProjectId,
        root: PathBuf,
        context: &RunContext,
        tool_round: u64,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> Result<ToolOutcome, RuntimeError> {
        if context.scope.project() != project || cancellation.is_cancelled() {
            return Ok(ToolOutcome::Denied {
                reason: "project file read is outside the authorized project".into(),
            });
        }
        let relative = ProjectRelativePath::new(
            call.arguments()["path"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
        .map_err(|_| RuntimeError::InvalidToolArguments)?;
        if ["offset", "max_bytes", "version"]
            .iter()
            .any(|field| call.arguments().get(field).is_some())
        {
            // A successful page proves the observed whole-file version for a next-round edit.
            crate::project_edit::invalidate_read(
                self,
                project,
                context.owner,
                context.run,
                relative.as_str(),
            );
            let request = match paging::Request::parse(call.arguments()) {
                Ok(request) => request,
                Err(error) => return Ok(error.outcome()),
            };
            let page_path = relative.clone();
            let result = tokio::task::spawn_blocking(move || {
                paging::read(&root, &page_path, &request, &cancellation)
            })
            .await
            .map_err(project_read_worker_failure)?;
            return match result {
                Ok((outcome, hash)) => {
                    if matches!(outcome, ToolOutcome::Success { .. }) {
                        crate::project_edit::record_read(
                            self,
                            project,
                            context.owner,
                            context.run,
                            tool_round,
                            &relative,
                            hash,
                        );
                    }
                    Ok(outcome)
                }
                Err(error) => Ok(error.outcome()),
            };
        }
        let read_path = relative.clone();
        let read_cancellation = cancellation.clone();
        let result = tokio::task::spawn_blocking(move || {
            read_project_text_or_first_page(&root, &read_path, &read_cancellation)
        })
        .await
        .map_err(project_read_worker_failure)??;
        let text = match result {
            DefaultProjectRead::Full(text) => text,
            DefaultProjectRead::Page(outcome, hash) => {
                crate::project_edit::invalidate_read(
                    self,
                    project,
                    context.owner,
                    context.run,
                    relative.as_str(),
                );
                if let Some(hash) = hash.filter(|_| matches!(outcome, ToolOutcome::Success { .. }))
                {
                    crate::project_edit::record_read(
                        self,
                        project,
                        context.owner,
                        context.run,
                        tool_round,
                        &relative,
                        hash,
                    );
                }
                return Ok(outcome);
            }
        };
        crate::project_edit::record_read(
            self,
            project,
            context.owner,
            context.run,
            tool_round,
            &relative,
            ContentHash::sha256(text.as_bytes()),
        );
        Ok(ToolOutcome::Success {
            content: vec![ContentBlock::Text { text }],
        })
    }
}

enum DefaultProjectRead {
    Full(String),
    Page(ToolOutcome, Option<ContentHash>),
}

/// Files over the size cap return their first bounded page and support versioned continuation.
fn read_project_text_or_first_page(
    root: &Path,
    relative: &ProjectRelativePath,
    cancellation: &CancellationToken,
) -> Result<DefaultProjectRead, RuntimeError> {
    let file = open_project_file(root, relative)?;
    if file.metadata().map_err(project_read_cause)?.len() > MAX_PROJECT_FILE_BYTES as u64 {
        let page = match paging::read(root, relative, &paging::Request::first_page(), cancellation)
        {
            Ok((outcome, hash)) => DefaultProjectRead::Page(outcome, Some(hash)),
            Err(error) => DefaultProjectRead::Page(error.outcome(), None),
        };
        return Ok(page);
    }
    read_project_text(root, relative).map(DefaultProjectRead::Full)
}

pub(super) fn read_project_text(
    root: &Path,
    relative: &ProjectRelativePath,
) -> Result<String, RuntimeError> {
    let root = fs::canonicalize(root).map_err(project_read_cause)?;
    let mut candidate = root.clone();
    for component in relative.as_str().split('/') {
        candidate.push(component);
        let metadata = fs::symlink_metadata(&candidate).map_err(project_read_cause)?;
        if metadata.file_type().is_symlink() {
            return Err(RuntimeError::ArtifactWrite);
        }
    }
    let resolved = fs::canonicalize(&candidate).map_err(project_read_cause)?;
    if !resolved.starts_with(&root) {
        return Err(RuntimeError::ArtifactWrite);
    }
    let metadata = fs::metadata(&resolved).map_err(project_read_cause)?;
    if !metadata.is_file() {
        return Err(RuntimeError::ArtifactWrite);
    }
    let Ok(capacity) = usize::try_from(metadata.len()) else {
        return Err(RuntimeError::ArtifactWrite);
    };
    let mut bytes = Vec::with_capacity(capacity);
    File::open(resolved)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(project_read_cause)?;
    String::from_utf8(bytes).map_err(project_read_cause)
}

fn project_read_cause(error: impl std::error::Error + Send + Sync + 'static) -> RuntimeError {
    // Preserve the existing public error text while keeping the underlying filesystem/UTF-8 cause.
    RuntimeError::ArtifactWriteCause(Box::new(error))
}

fn project_read_worker_failure(error: JoinError) -> RuntimeError {
    RuntimeError::StoreWorkerFailedCause(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    #[test]
    fn project_file_read_io_failure_retains_cause_and_public_message() {
        let directory = tempfile::tempdir().unwrap();
        let path = ProjectRelativePath::new("missing.txt".to_owned()).unwrap();

        let error = read_project_text(directory.path(), &path).unwrap_err();

        assert_eq!(
            error.to_string(),
            "provider stream output could not be durably written"
        );
        assert!(
            error
                .source()
                .and_then(|cause| cause.downcast_ref::<std::io::Error>())
                .is_some()
        );
    }

    #[test]
    fn internal_project_text_read_is_not_capped_at_public_page_threshold() {
        let directory = tempfile::tempdir().unwrap();
        let path = ProjectRelativePath::new("large.txt".to_owned()).unwrap();
        let contents = "x".repeat(MAX_PROJECT_FILE_BYTES + 1);
        fs::write(directory.path().join(path.as_str()), &contents).unwrap();

        assert_eq!(
            read_project_text(directory.path(), &path).unwrap(),
            contents
        );
    }

    #[tokio::test]
    async fn project_file_read_worker_failure_retains_join_cause_and_public_message() {
        let join_error = tokio::task::spawn_blocking(|| panic!("worker failure sentinel"))
            .await
            .unwrap_err();

        let error = project_read_worker_failure(join_error);

        assert_eq!(error.to_string(), "blocking Store worker failed");
        assert!(
            error
                .source()
                .and_then(|cause| cause.downcast_ref::<JoinError>())
                .is_some()
        );
    }
}
