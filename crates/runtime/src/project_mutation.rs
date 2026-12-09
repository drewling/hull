use crate::Runtime;
#[cfg(not(windows))]
use crate::project_file_write::atomic_replace_project_file;
#[cfg(windows)]
use crate::project_file_write::atomic_replace_project_file_for_edit;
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
    UnsupportedPlatform,
    OutcomeUnknown,
}

impl Runtime {
    pub(crate) async fn write_project_file<R>(
        &self,
        target: ProjectMutationTarget,
        expected_hash: Option<ContentHash>,
        after: Option<R>,
        claim_owner: Option<SeatId>,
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
        let identity = target.identity.clone();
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
                if let Some(owner) = claim_owner
                    && let Some(holder) = runtime.other_file_claim_holder(&identity, owner)
                {
                    return Ok(InstallResult::Claimed(holder));
                }
                #[cfg(windows)]
                let installed =
                    atomic_replace_project_file_for_edit(&target, expected_hash.as_ref(), after);
                #[cfg(not(windows))]
                let installed = atomic_replace_project_file(&target, expected_hash.as_ref(), after);
                if let (Some(owner), Ok(Some(new_hash))) = (claim_owner, &installed) {
                    runtime.record_file_saved(&identity, owner, Some(new_hash.clone()));
                }
                Ok(InstallResult::Written(installed))
            })
            .await;
        let installed = match result {
            Ok(InstallResult::Claimed(holder)) => {
                return Err(ProjectMutationWriteError::Claimed(holder));
            }
            Ok(InstallResult::Written(installed)) => installed,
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
            Ok(None) | Err(ProjectFileWriteError::Conflict) => Ok(None),
            Err(ProjectFileWriteError::InvalidPath) => Err(ProjectMutationWriteError::InvalidPath),
            Err(ProjectFileWriteError::UnsupportedPlatform) => {
                Err(ProjectMutationWriteError::UnsupportedPlatform)
            }
            Err(ProjectFileWriteError::Io) => Err(ProjectMutationWriteError::OutcomeUnknown),
        }
    }
}

enum InstallResult {
    Claimed(SeatId),
    Written(Result<Option<ContentHash>, ProjectFileWriteError>),
}
