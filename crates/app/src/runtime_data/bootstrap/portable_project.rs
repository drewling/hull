use super::RuntimeHostData;
use hull_runtime::{ProjectFolderImport, ProjectFolderImportError};
use std::path::PathBuf;

pub(crate) enum PortableProjectFolderOutcome {
    NotDefined,
    Imported(ProjectFolderImport),
    InvalidDefinition,
    Conflict,
    Unavailable,
}

impl RuntimeHostData {
    pub(crate) async fn import_project_folder(
        &self,
        root: PathBuf,
    ) -> PortableProjectFolderOutcome {
        // The person asked for this folder, so a full read queue is waited out rather than shown as
        // "Could not open"; only a stopped host is refused.
        let runtime = self.runtime.clone();
        self.tracker
            .wait_and_drain(&self.executor, async move {
                match runtime.import_project_folder(root).await {
                    Ok(Some(import)) => PortableProjectFolderOutcome::Imported(import),
                    Ok(None) => PortableProjectFolderOutcome::NotDefined,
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
