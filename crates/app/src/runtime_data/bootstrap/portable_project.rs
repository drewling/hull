use super::RuntimeHostData;
use hull_runtime::{ProjectFolderAdded, ProjectFolderImportError};
use std::path::PathBuf;

pub(crate) enum PortableProjectFolderOutcome {
    Added(ProjectFolderAdded),
    InvalidDefinition,
    Conflict,
    Unavailable,
}

impl RuntimeHostData {
    pub(crate) async fn add_folder_as_project(
        &self,
        root: PathBuf,
    ) -> PortableProjectFolderOutcome {
        // The person asked for this folder, so a full read queue is waited out rather than shown as
        // "Could not open"; only a stopped host is refused.
        let runtime = self.runtime.clone();
        self.tracker
            .wait_and_drain(&self.executor, async move {
                match runtime.add_folder_as_project(root).await {
                    Ok(added) => PortableProjectFolderOutcome::Added(added),
                    Err(error) => map_import_error(&error),
                }
            })
            .await
            .unwrap_or(PortableProjectFolderOutcome::Unavailable)
    }
}

fn map_import_error(error: &ProjectFolderImportError) -> PortableProjectFolderOutcome {
    if error.is_conflict() {
        return PortableProjectFolderOutcome::Conflict;
    }
    match error {
        ProjectFolderImportError::Definition(_) => PortableProjectFolderOutcome::InvalidDefinition,
        ProjectFolderImportError::Runtime(_) => PortableProjectFolderOutcome::Unavailable,
    }
}
