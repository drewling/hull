use crate::{MAX_PROJECT_FILE_BYTES, Runtime, RuntimeError};
use hull_core::{ContentHash, ProjectId, ProjectRelativePath, RunContext, ToolCall, ToolOutcome};
use std::{
    io::{Read, Seek},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

mod open;
mod paging;
pub use open::open as open_project_file;
pub(crate) use open::open_path as open_project_path;

// JSON can expand a control byte to six bytes. Keep inline text reads small enough for that
// expansion plus the transcript Message/ToolResult wrapper to fit Store's 1 MiB page budget.
const MAX_INLINE_PROJECT_READ_BYTES: u64 = (MAX_PROJECT_FILE_BYTES / 8) as u64;

impl Runtime {
    pub(super) async fn project_file_read(
        &self,
        selection: (ProjectId, bool),
        root: PathBuf,
        context: &RunContext,
        tool_round: u64,
        call: &ToolCall,
        cancellation: CancellationToken,
    ) -> Result<ToolOutcome, RuntimeError> {
        let (project, validated_target) = selection;
        if (context.project() != Some(project) && !validated_target) || cancellation.is_cancelled()
        {
            return Ok(ToolOutcome::Denied {
                reason: "project file read is outside the authorized project".into(),
            });
        }
        let path = call.arguments()["path"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if !crate::project_root::file_tool_path_allowed(self, &root, Path::new(&path)).await? {
            return Ok(ToolOutcome::Denied {
                reason: "file path is outside the project folder".into(),
            });
        }
        let resolve_root = root.clone();
        let resolve_path = path.clone();
        let target = tokio::task::spawn_blocking(move || {
            crate::project_file_write::resolve_project_mutation_target(
                &resolve_root,
                &resolve_path,
                false,
            )
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)?
        .ok();
        let resolved_path = target
            .as_ref()
            .map(|target| target.absolute_path.clone())
            .unwrap_or_else(|| root.join(&path));
        let identity = target.map(|target| target.identity);
        if ["offset", "max_bytes", "version"]
            .iter()
            .any(|field| call.arguments().get(field).is_some())
        {
            // A continuation replaces the prior receipt with authority for only this page.
            crate::project_edit::invalidate_read(self, project, context.owner, context.run, &path);
            let request = match paging::Request::parse(call.arguments()) {
                Ok(request) => request,
                Err(error) => return Ok(error.outcome()),
            };
            let page_path = resolved_path.clone();
            let page = tokio::task::spawn_blocking(move || {
                paging::read(&page_path, &request, &cancellation)
            })
            .await
            .map_err(RuntimeError::StoreWorkerFailedCause)?;
            let page = match page {
                Ok(page) => page,
                Err(error) => return Ok(error.outcome()),
            };
            if let Some(identity) = identity.as_ref() {
                crate::project_edit::record_read(
                    self,
                    (
                        project,
                        context.owner,
                        context.run,
                        tool_round,
                        path.clone(),
                    ),
                    crate::project_edit::ReadReceipt {
                        hash: page.version,
                        page_range: Some(page.offset..page.end_offset),
                        identity: identity.clone(),
                    },
                );
            }
            return Ok(page.outcome);
        }
        let read_path = resolved_path.clone();
        let read_cancellation = cancellation.clone();
        let result = tokio::task::spawn_blocking(move || {
            read_project_text_or_first_page(&read_path, &read_cancellation)
        })
        .await
        .map_err(RuntimeError::StoreWorkerFailedCause)??;
        let text = match result {
            DefaultProjectRead::Full(text) => text,
            DefaultProjectRead::Page(page) => {
                if let Some(identity) = identity.as_ref() {
                    crate::project_edit::record_read(
                        self,
                        (
                            project,
                            context.owner,
                            context.run,
                            tool_round,
                            path.clone(),
                        ),
                        crate::project_edit::ReadReceipt {
                            hash: page.version,
                            page_range: Some(page.offset..page.end_offset),
                            identity: identity.clone(),
                        },
                    );
                }
                return Ok(page.outcome);
            }
            DefaultProjectRead::Failed(outcome) => return Ok(outcome),
        };
        if let Some(identity) = identity.as_ref() {
            crate::project_edit::record_read(
                self,
                (
                    project,
                    context.owner,
                    context.run,
                    tool_round,
                    path.clone(),
                ),
                crate::project_edit::ReadReceipt {
                    hash: ContentHash::sha256(text.as_bytes()),
                    page_range: None,
                    identity: identity.clone(),
                },
            );
        }
        Ok(crate::tools::tool_success(text))
    }
}

enum DefaultProjectRead {
    Full(String),
    Page(paging::PageRead),
    Failed(ToolOutcome),
}

/// Files over the size cap return their first bounded page and support versioned continuation.
fn read_project_text_or_first_page(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<DefaultProjectRead, RuntimeError> {
    let mut file = open::open_path(path)?;
    if file.metadata().map_err(project_read_cause)?.len() > MAX_INLINE_PROJECT_READ_BYTES {
        return Ok(read_first_page(file, cancellation));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_INLINE_PROJECT_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(project_read_cause)?;
    if bytes.len() as u64 > MAX_INLINE_PROJECT_READ_BYTES {
        file.seek(std::io::SeekFrom::Start(0))
            .map_err(project_read_cause)?;
        return Ok(read_first_page(file, cancellation));
    }
    String::from_utf8(bytes)
        .map(DefaultProjectRead::Full)
        .map_err(project_read_cause)
}

fn read_first_page(file: std::fs::File, cancellation: &CancellationToken) -> DefaultProjectRead {
    match paging::read_file(file, &paging::Request::first_page(), cancellation) {
        Ok(page) => DefaultProjectRead::Page(page),
        Err(error) => DefaultProjectRead::Failed(error.outcome()),
    }
}

pub(super) fn read_project_text(
    root: &Path,
    relative: &ProjectRelativePath,
) -> Result<String, RuntimeError> {
    read_text(open_project_file(root, relative)?)
}

pub(crate) fn read_project_text_path(path: &Path) -> Result<String, RuntimeError> {
    read_text(open::open_path(path)?)
}

fn read_text(mut file: std::fs::File) -> Result<String, RuntimeError> {
    let Ok(capacity) = usize::try_from(file.metadata().map_err(project_read_cause)?.len()) else {
        return Err(RuntimeError::ArtifactWrite);
    };
    let mut bytes = Vec::with_capacity(capacity);
    file.read_to_end(&mut bytes).map_err(project_read_cause)?;
    String::from_utf8(bytes).map_err(project_read_cause)
}

fn project_read_cause(error: impl std::error::Error + Send + Sync + 'static) -> RuntimeError {
    // Preserve the existing public error text while keeping the underlying filesystem/UTF-8 cause.
    RuntimeError::ArtifactWriteCause(Box::new(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ContentBlock, Message, MessageId, Role, ToolCallId, ToolResult};
    use std::{error::Error, fs};

    #[test]
    fn project_file_read_io_failure_retains_cause_and_public_message() {
        let directory = tempfile::tempdir().unwrap();
        let path = ProjectRelativePath::new("missing.txt".to_owned()).unwrap();

        let error =
            read_project_text(&fs::canonicalize(directory.path()).unwrap(), &path).unwrap_err();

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
            read_project_text(&fs::canonicalize(directory.path()).unwrap(), &path).unwrap(),
            contents
        );
    }

    #[test]
    fn maximum_size_project_read_pages_before_tool_result_exceeds_transcript_budget() {
        let directory = tempfile::tempdir().unwrap();
        let path = ProjectRelativePath::new("large.txt".to_owned()).unwrap();
        fs::write(
            directory.path().join(path.as_str()),
            "\0".repeat(MAX_PROJECT_FILE_BYTES),
        )
        .unwrap();

        let read = read_project_text_or_first_page(
            &directory.path().join(path.as_str()),
            &CancellationToken::new(),
        )
        .unwrap();
        let DefaultProjectRead::Page(page) = read else {
            panic!("the maximum-size file must use the bounded page response");
        };
        let message = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                ToolCallId::new(),
                page.outcome,
            ))],
        );

        assert!(serde_json::to_vec(&message).unwrap().len() <= 1_048_576);
    }
}
