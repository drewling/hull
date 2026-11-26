use crate::{Runtime, project_file_write::atomic_replace_project_file};
use hull_core::ContentHash;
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
    InvalidPath,
    OutcomeUnknown,
}

impl Runtime {
    pub(crate) async fn write_project_file<R>(
        &self,
        target: ProjectMutationTarget,
        expected_hash: Option<ContentHash>,
        after: Option<R>,
        cancellation: CancellationToken,
        root: Option<std::sync::Arc<crate::project_root::BoundProjectRoot>>,
    ) -> Result<Option<ProjectMutationWriteResult>, ProjectMutationWriteError>
    where
        R: Read + Send + 'static,
    {
        if cancellation.is_cancelled() {
            return Err(ProjectMutationWriteError::Cancelled);
        }
        let mutation_lock = self.inner.project_mutation_lock.clone();
        let display_path = target.display_path.clone();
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
                Ok(if let Some(root) = root {
                    crate::project_file_write::atomic_replace_in_project(
                        &root,
                        &target,
                        expected_hash.as_ref(),
                        after,
                    )
                } else {
                    atomic_replace_project_file(&target, expected_hash.as_ref(), after)
                })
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
            Ok(None) | Err(ProjectFileWriteError::Conflict) => Ok(None),
            Err(ProjectFileWriteError::InvalidPath) => Err(ProjectMutationWriteError::InvalidPath),
            Err(ProjectFileWriteError::Io) => Err(ProjectMutationWriteError::OutcomeUnknown),
        }
    }
}
