use crate::{Runtime, RuntimeError, runtime_error::RuntimeStoreFailure};
use hull_core::{ProjectCreationOutcome, ProjectId};
use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ProjectFolderImportError {
    #[error("project definition is missing or cannot be read")]
    Read,
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl ProjectFolderImportError {
    #[must_use]
    pub fn is_conflict(&self) -> bool {
        matches!(
            self,
            Self::Runtime(RuntimeError::Store(RuntimeStoreFailure(
                hull_store::StoreError::Project(hull_store::ProjectErrorKind::DefinitionConflict)
            )))
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectFolderImport {
    pub project: ProjectId,
    pub name: String,
    pub created: bool,
}

/// What [`Runtime::add_folder_as_project`] did with the folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectFolderAdded {
    /// The folder carried a team definition, now current in the store.
    Imported(ProjectFolderImport),
    Created {
        project: ProjectId,
        name: String,
    },
    AlreadyExists(ProjectId),
}

impl Runtime {
    /// Adds a folder as a project: a team definition is imported, otherwise the folder becomes a
    /// new project named after it. Asking again for the same folder returns the existing project.
    /// Open folder and the `add_project` tool share this path.
    ///
    /// # Errors
    ///
    /// Returns an error when the folder is not a directory, its definition conflicts with an
    /// existing project, or the project cannot be saved.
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
