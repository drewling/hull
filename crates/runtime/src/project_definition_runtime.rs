use crate::runtime_error::RuntimeStoreFailure;
use crate::{
    Runtime, RuntimeError,
    project_definition::{
        ProjectDefinitionError, ProjectFolderImport, ProjectFolderImportError,
        discover_project_definition, store_import_input,
    },
};
use hull_store::ProjectDefinitionImportOutcome;
use std::path::PathBuf;

impl Runtime {
    /// Imports a complete portable project definition without opening host integrations.
    ///
    /// Returns `Ok(None)` when no supported definition is present or the only definition is
    /// invalid, allowing callers to retain ordinary folder-as-project behavior. Store applies
    /// each valid graph atomically.
    ///
    /// # Errors
    ///
    /// Returns an error when a definition is invalid, exceeds size limits, escapes the selected
    /// root, changes while being read, or conflicts with existing local project data.
    pub async fn import_project_folder(
        &self,
        selected_root: PathBuf,
    ) -> Result<Option<ProjectFolderImport>, ProjectFolderImportError> {
        let _operation = self.begin_public_operation()?;
        let team_root = selected_root.clone();
        let (validated, bound) =
            match tokio::task::spawn_blocking(move || discover_project_definition(&selected_root))
                .await
                .map_err(RuntimeError::StoreWorkerFailedCause)?
            {
                Ok(validated) => validated,
                Err(ProjectDefinitionError::NoDefinition) => {
                    return self.import_project_team_definition(team_root).await;
                }
                Err(error) => return Err(error.into()),
            };
        let input = store_import_input(validated)?;
        let project = input.project;
        let name = input.name.clone();
        let bound = std::sync::Arc::new(bound);
        let inner = self.inner.clone();
        let outcome = self
            .store_change(None, None, move |store| {
                let outcome = store.import_project_definition(input)?;
                inner
                    .project_roots
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .entry(project)
                    .or_insert(Some(bound));
                Ok(outcome)
            })
            .await
            .map_err(|error| match error {
                RuntimeError::Store(RuntimeStoreFailure(
                    hull_store::StoreError::Project(
                        hull_store::ProjectErrorKind::InvalidDefinition,
                    )
                    | hull_store::StoreError::Project(hull_store::ProjectErrorKind::InvalidName),
                )) => ProjectFolderImportError::Definition(ProjectDefinitionError::Invalid),
                error => ProjectFolderImportError::Runtime(error),
            })?;
        self.prepare_project_team_definition(project).await?;
        Ok(Some(ProjectFolderImport {
            project,
            name,
            created: matches!(outcome, ProjectDefinitionImportOutcome::Created),
        }))
    }
}
