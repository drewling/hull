use crate::runtime_error::RuntimeStoreFailure;
use crate::{
    Runtime, RuntimeError,
    project_definition::{
        ProjectDefinitionError, ProjectFolderImport, ProjectFolderImportError,
        discover_project_definition, store_import_input,
    },
};
use hull_core::{ProjectCreationOutcome, ProjectId};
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
                    .or_insert_with(|| crate::project_root::PinnedRoot::bound(bound));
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

    /// Adds a folder as a project: a portable or team definition is imported, otherwise the
    /// folder becomes a new project named after it. Asking again for the same folder returns the
    /// existing project. Open folder and the `add_project` tool share this path.
    ///
    /// # Errors
    ///
    /// Returns an error when the folder is not a directory, its definition is invalid or
    /// conflicts with an existing project, or the project cannot be saved.
    pub async fn add_folder_as_project(
        &self,
        root: PathBuf,
    ) -> Result<ProjectFolderAdded, ProjectFolderImportError> {
        if let Some(import) = self.import_project_folder(root.clone()).await? {
            return Ok(ProjectFolderAdded::Imported(import));
        }
        let name = root
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("Project")
            .to_owned();
        Ok(
            match self
                .create_project(ProjectId::new(), name.clone(), root)
                .await?
            {
                ProjectCreationOutcome::Created(project) => {
                    ProjectFolderAdded::Created { project, name }
                }
                ProjectCreationOutcome::AlreadyExists(project) => {
                    ProjectFolderAdded::AlreadyExists(project)
                }
            },
        )
    }
}

/// What [`Runtime::add_folder_as_project`] did with the folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectFolderAdded {
    /// The folder carried a project definition, now current in the store.
    Imported(ProjectFolderImport),
    Created {
        project: ProjectId,
        name: String,
    },
    AlreadyExists(ProjectId),
}
