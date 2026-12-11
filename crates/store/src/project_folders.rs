use super::{ProjectId, Store, StoreError, validate_project_exists};
use hull_core::{ProjectFolder, ProjectFolders};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::{Path, PathBuf};

impl Store {
    /// Reads every folder of a project, its registered root first.
    ///
    /// # Errors
    /// Returns `NotFound` for an unknown project, or a storage error.
    pub fn project_folders(&self, project: ProjectId) -> Result<ProjectFolders, StoreError> {
        self.with_connection(|connection| load_folders(connection, project))
    }

    /// Adds an existing folder to a project under its last path component.
    ///
    /// # Errors
    /// Returns `InvalidRoot` for a relative or non-UTF-8 path, `FolderNameTaken` when the project
    /// already has a folder with that name, `NotFound` for an unknown project, or a storage error.
    pub fn add_project_folder(
        &self,
        project: ProjectId,
        root: &Path,
    ) -> Result<ProjectFolder, StoreError> {
        let root_text = root
            .to_str()
            .filter(|_| root.is_absolute())
            .ok_or(StoreError::Project(crate::ProjectErrorKind::InvalidRoot))?;
        let folder = ProjectFolder::at(root.to_path_buf());
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let folders = load_folders(&transaction, project)?;
            if folders.folders().any(|existing| existing.name == folder.name) {
                return Err(StoreError::Project(
                    crate::ProjectErrorKind::FolderNameTaken,
                ));
            }
            transaction.execute(
                "INSERT INTO project_folders(project_id,name,root,sort_order)
                 VALUES(?1,?2,?3,(SELECT COALESCE(MAX(sort_order)+1,0) FROM project_folders WHERE project_id=?1))",
                params![project.to_string(), folder.name, root_text],
            )?;
            transaction.commit()?;
            Ok(folder)
        })
    }

    /// Removes an added folder by name. Files on disk are untouched.
    ///
    /// # Errors
    /// Returns `NotFound` when the project has no added folder with that name, or a storage error.
    pub fn remove_project_folder(&self, project: ProjectId, name: &str) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let removed = connection.execute(
                "DELETE FROM project_folders WHERE project_id=?1 AND name=?2",
                params![project.to_string(), name],
            )?;
            if removed == 1 {
                Ok(())
            } else {
                Err(StoreError::Project(crate::ProjectErrorKind::NotFound))
            }
        })
    }
}

pub(crate) fn load_folders(
    connection: &Connection,
    project: ProjectId,
) -> Result<ProjectFolders, StoreError> {
    let root: String = connection
        .query_row(
            "SELECT root FROM projects WHERE id=?1",
            [project.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Project(crate::ProjectErrorKind::NotFound))?;
    let mut statement = connection
        .prepare("SELECT name,root FROM project_folders WHERE project_id=?1 ORDER BY sort_order")?;
    let added = statement
        .query_map([project.to_string()], |row| {
            Ok(ProjectFolder {
                name: row.get(0)?,
                root: PathBuf::from(row.get::<_, String>(1)?),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ProjectFolders::new(PathBuf::from(root), added))
}

/// Rejects a new registered root whose name an added folder already uses.
pub(crate) fn check_root_name(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    root: &Path,
) -> Result<(), StoreError> {
    validate_project_exists(transaction, project)?;
    let name = ProjectFolder::at(root.to_path_buf()).name;
    let taken: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_folders WHERE project_id=?1 AND name=?2)",
        params![project.to_string(), name],
        |row| row.get(0),
    )?;
    if taken {
        Err(StoreError::Project(
            crate::ProjectErrorKind::FolderNameTaken,
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn added_folders_keep_their_order_and_unique_names() {
        let directory = TempDir::new().unwrap();
        let store = Store::open(directory.path().join("hull.sqlite3")).unwrap();
        let project = ProjectId::new();
        store
            .create_project(project, "Product", &directory.path().join("work/app"))
            .unwrap();
        store
            .add_project_folder(project, &directory.path().join("repos/api"))
            .unwrap();
        store
            .add_project_folder(project, &directory.path().join("repos/website"))
            .unwrap();
        for taken in ["elsewhere/app", "other/api"] {
            assert!(matches!(
                store.add_project_folder(project, &directory.path().join(taken)),
                Err(StoreError::Project(
                    crate::ProjectErrorKind::FolderNameTaken
                ))
            ));
        }
        assert!(matches!(
            store.set_project_root(project, &directory.path().join("moved/api")),
            Err(StoreError::Project(
                crate::ProjectErrorKind::FolderNameTaken
            ))
        ));
        let names = |store: &Store| {
            store
                .project_folders(project)
                .unwrap()
                .folders()
                .map(|folder| folder.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&store), ["app", "api", "website"]);
        store.remove_project_folder(project, "api").unwrap();
        assert_eq!(names(&store), ["app", "website"]);
        assert!(store.remove_project_folder(project, "app").is_err());
        store.delete_project(project).unwrap();
    }
}
