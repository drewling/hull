use crate::{Runtime, project_file_write::atomic_replace_project_file};
use hull_core::{ContentHash, SeatId};
use std::io::Read;
use tokio_util::sync::CancellationToken;

use super::project_file_write::{ProjectFileWriteError, ProjectMutationTarget};

pub(crate) struct ProjectMutationWriteResult {
    pub(crate) path: String,
    pub(crate) new_hash: ContentHash,
}

#[derive(Debug)]
pub(crate) enum ProjectMutationWriteError {
    Cancelled,
    Claimed(SeatId),
    InvalidPath,
    OutcomeUnknown,
}

impl Runtime {
    pub(crate) async fn write_project_file<R>(
        &self,
        target: ProjectMutationTarget,
        seat: SeatId,
        expected_hash: Option<ContentHash>,
        after: Option<R>,
        cancellation: CancellationToken,
    ) -> Result<Option<ProjectMutationWriteResult>, ProjectMutationWriteError>
    where
        R: Read + Send + 'static,
    {
        if cancellation.is_cancelled() {
            return Err(ProjectMutationWriteError::Cancelled);
        }
        let mutation_lock = self.inner.project_mutation_lock.clone();
        let display_path = target.display_path.clone();
        let runtime = self.clone();
        let result = self
            .blocking_call(move || {
                let _mutation = mutation_lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if cancellation.is_cancelled() {
                    return Err(crate::RuntimeError::Provider(
                        hull_providers::ProviderError::Cancelled,
                    ));
                }
                if let Some(holder) = runtime.file_claim_holder(&target.identity, seat) {
                    return Ok(Err(ProjectMutationWriteError::Claimed(holder)));
                }
                match atomic_replace_project_file(&target, expected_hash.as_ref(), after) {
                    Ok(Some(hash)) => {
                        runtime.record_file_saved(&target.identity, seat, Some(hash.clone()));
                        Ok(Ok(Some(hash)))
                    }
                    Ok(None) | Err(ProjectFileWriteError::Conflict) => Ok(Ok(None)),
                    Err(ProjectFileWriteError::InvalidPath) => {
                        Ok(Err(ProjectMutationWriteError::InvalidPath))
                    }
                    Err(ProjectFileWriteError::Io) => {
                        Ok(Err(ProjectMutationWriteError::OutcomeUnknown))
                    }
                }
            })
            .await;
        let installed = match result {
            Ok(installed) => installed,
            Err(crate::RuntimeError::Provider(hull_providers::ProviderError::Cancelled)) => {
                return Err(ProjectMutationWriteError::Cancelled);
            }
            Err(_) => return Err(ProjectMutationWriteError::OutcomeUnknown),
        };
        match installed {
            Ok(Some(new_hash)) => Ok(Some(ProjectMutationWriteResult {
                path: display_path,
                new_hash,
            })),
            Ok(None) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
