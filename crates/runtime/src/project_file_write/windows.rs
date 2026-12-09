use crate::{Runtime, tools::tool_error};
use hull_core::{ContentBlock, ContentHash, ProjectId, ProjectRelativePath, SeatId, ToolOutcome};
use std::{io, path::PathBuf};
use tokio_util::sync::CancellationToken;

impl Runtime {
    pub(super) async fn create_windows_project_file(
        &self,
        (project, owner): (ProjectId, SeatId),
        root: PathBuf,
        path: String,
        content: String,
        expected_hash: Option<ContentHash>,
        cancellation: CancellationToken,
    ) -> ToolOutcome {
        let Ok(path) = ProjectRelativePath::new(path) else {
            return tool_error(
                "invalid_path",
                "The new file needs a project-relative path.",
            );
        };
        let Ok(bound) = self.bound_project_root(project).await else {
            return tool_error("invalid_path", "The project folder is unavailable.");
        };
        if bound.path() != root.as_path() {
            return tool_error("invalid_path", "The project folder changed.");
        }
        let mutation_lock = self.inner.project_mutation_lock.clone();
        let runtime = self.clone();
        let result = self.blocking_call(move || {
            let _mutation = mutation_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if cancellation.is_cancelled() {
                return Ok(Ok(ToolOutcome::Cancelled));
            }
            if bound.verify_current().is_err() {
                return Ok(Ok(tool_error("invalid_path", "The project folder changed.")));
            }
            let (outcome, saved_identity) = match expected_hash.as_ref() {
                Some(expected) => match bound.existing_file_claim_identity(&path) {
                    Ok(identity) => {
                        if let Some(holder) = runtime.other_file_claim_holder(&identity, owner) {
                            return Ok(Err(holder));
                        }
                        (bound.replace_file(&path, &identity, expected, content.as_bytes()), Some(identity))
                    }
                    Err(error) => (Err(error), None),
                },
                None => (bound.create_file(&path, content.as_bytes()).map(|()| true), None),
            };
            Ok(Ok(match outcome {
                Ok(true) if bound.verify_current().is_ok() => {
                    let hash = ContentHash::sha256(content.as_bytes());
                    if let Some(identity) = saved_identity.or_else(|| bound.existing_file_claim_identity(&path).ok()) {
                        runtime.record_file_saved(&identity, owner, Some(hash.clone()));
                    }
                    ToolOutcome::Success {
                        content: vec![ContentBlock::Text { text: format!("installed {path} {hash}") }],
                    }
                }
                Ok(true) => tool_error(
                    "outcome_unknown",
                    "The project folder changed during publication. Inspect the file before retrying.",
                ),
                Ok(false) => tool_error(
                    "write_conflict",
                    "The file changed before the replacement could be installed.",
                ),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    tool_error("write_conflict", "A file already exists at this path.")
                }
                Err(error)
                    if expected_hash.is_some()
                        && (error.kind() == io::ErrorKind::NotFound
                            || error.raw_os_error() == Some(32)) =>
                {
                    tool_error(
                        "write_conflict",
                        "The existing file was missing or busy before the replacement.",
                    )
                }
                Err(error) if matches!(error.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData | io::ErrorKind::NotFound) => {
                    tool_error("invalid_path", "The file path could not be used safely.")
                }
                Err(error) => {
                    tracing::debug!(kind = ?error.kind(), os_error = ?error.raw_os_error(), "Windows project file publication failed");
                    tool_error("write_failed", "Windows could not publish the project file while preserving its access controls.")
                }
            }))
        })
        .await;
        match result {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(holder)) => tool_error(
                "file_claimed",
                format!(
                    "{} is editing this file",
                    self.seat_display_name(holder).await
                ),
            ),
            Err(_) => tool_error(
                "outcome_unknown",
                "Inspect the file before retrying the write.",
            ),
        }
    }
}
