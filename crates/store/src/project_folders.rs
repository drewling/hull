use super::{ProjectId, Store, StoreError, validate_project_exists};
use crate::seat_working_directory::decode_checkout_path;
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

    /// For each project name, its folders at each seat's own checkout and then at the registered
    /// root. A Hull-chat file reference may prefix a path with its project's displayed name.
    ///
    /// # Errors
    /// Returns a storage error.
    pub fn all_named_project_folders(
        &self,
    ) -> Result<Vec<(ProjectId, String, ProjectFolders)>, StoreError> {
        self.with_connection(|connection| {
            let mut projects = connection.prepare(
                "SELECT id,name FROM projects ORDER BY (archived_at IS NOT NULL),sort_order,id",
            )?;
            let projects = projects
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            let mut checkouts = connection.prepare(
                "SELECT checkout_path FROM seats WHERE project_id=?1 AND checkout_path IS NOT NULL ORDER BY (role='lead') DESC,created_at",
            )?;
            let mut folders = Vec::new();
            for (id, name) in projects {
                let project = crate::parse_id(&id)?;
                let base = load_folders(connection, project)?;
                for bytes in checkouts.query_map([&id], |row| row.get::<_, Vec<u8>>(0))? {
                    let checkout = decode_checkout_path(bytes?)?;
                    folders.push((project, name.clone(), base.clone().with_root_at(checkout)));
                }
                folders.push((project, name, base));
            }
            Ok(folders)
        })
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

/// Every project's added folders, keyed by project id, for building a project list page.
pub(crate) fn added_folders_by_project(
    connection: &Connection,
) -> Result<std::collections::HashMap<String, Vec<ProjectFolder>>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT project_id,name,root FROM project_folders ORDER BY project_id,sort_order",
    )?;
    let mut rows = statement.query([])?;
    let mut folders = std::collections::HashMap::<String, Vec<ProjectFolder>>::new();
    while let Some(row) = rows.next()? {
        folders.entry(row.get(0)?).or_default().push(ProjectFolder {
            name: row.get(1)?,
            root: PathBuf::from(row.get::<_, String>(2)?),
        });
    }
    Ok(folders)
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
        let listed = store.list_projects(0, 10).unwrap().projects;
        assert_eq!(listed[0].added_folders.len(), 1);
        assert_eq!(listed[0].added_folders[0].name, "website");
        assert!(store.remove_project_folder(project, "app").is_err());
        store.delete_project(project).unwrap();
    }

    #[test]
    fn seat_checkouts_keep_native_paths_across_store_reopen() {
        use crate::SeatId;
        use hull_core::{Actor, CreateSeatInput};
        use std::ffi::OsString;

        #[cfg(unix)]
        use std::os::unix::ffi::OsStringExt;
        #[cfg(windows)]
        use std::os::windows::ffi::OsStringExt;

        let directory = TempDir::new().unwrap();
        let database = directory.path().join("hull.sqlite3");
        let project = ProjectId::new();
        let store = Store::open(&database).unwrap();
        let root = directory.path().join("app");
        store.create_project(project, "Product", &root).unwrap();
        #[cfg(unix)]
        let non_unicode = OsString::from_vec(vec![0xff]);
        #[cfg(windows)]
        let non_unicode = OsString::from_wide(&[0xd800]);
        let checkouts = [
            (SeatId::new(), directory.path().join("café")),
            (SeatId::new(), directory.path().join(non_unicode)),
        ];
        for (index, (seat, checkout)) in checkouts.iter().enumerate() {
            store
                .create_seat_configured(CreateSeatInput {
                    project,
                    seat: *seat,
                    name: format!("Worker {index}"),
                    role: "worker".into(),
                    icon: None,
                    role_prompt: None,
                    actor: Actor::User,
                    initial_model: None,
                    checkout: Some(checkout.clone()),
                    first_brief: None,
                })
                .unwrap();
        }
        drop(store);

        let store = Store::open(&database).unwrap();
        let folders = store.all_named_project_folders().unwrap();
        for (seat, checkout) in checkouts {
            let working = store.seat_working_directory(project, seat).unwrap();
            assert_eq!(working.checkout.as_ref(), Some(&checkout));
            assert!(
                folders
                    .iter()
                    .any(|(id, _, folders)| *id == project && folders.root() == checkout)
            );
        }
        assert_eq!(folders.last().unwrap().2.root(), root);
    }
}
