use super::{ReadAdmission, RuntimeHostData};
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
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy | ReadAdmission::Closed => {
                return PortableProjectFolderOutcome::Unavailable;
            }
        };
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::{ProjectId, SeatId};

    #[test]
    fn folder_import_adapter_distinguishes_success_conflict_and_invalid_input() {
        let root = tempfile::tempdir().expect("temporary data root");
        let executor = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("test executor");
        executor.block_on(async {
            let runtime = hull_runtime::Runtime::new(
                hull_runtime::Store::open(root.path().join("store.sqlite")).expect("test Store"),
                root.path().join("artifacts"),
                vec![],
                vec![],
            )
            .expect("test Runtime");
            let data = crate::runtime_data::bootstrap::test_support::runtime_project_data(
                runtime,
                executor.handle().clone(),
                ProjectId::new(),
                "Current project",
            );

            let folder = tempfile::tempdir().expect("portable project folder");
            let project = ProjectId::new();
            let lead = SeatId::new();
            write_definition(folder.path(), project, lead, "Portable project");
            assert!(matches!(
                data.import_project_folder(folder.path().to_path_buf())
                    .await,
                PortableProjectFolderOutcome::Imported(ProjectFolderImport { created: true, .. })
            ));
            assert!(matches!(
                data.import_project_folder(folder.path().to_path_buf())
                    .await,
                PortableProjectFolderOutcome::Imported(ProjectFolderImport { created: false, .. })
            ));

            write_definition(folder.path(), project, lead, "Changed project name");
            assert!(matches!(
                data.import_project_folder(folder.path().to_path_buf())
                    .await,
                PortableProjectFolderOutcome::Conflict
            ));

            let malformed = tempfile::tempdir().expect("malformed folder");
            std::fs::create_dir_all(malformed.path().join(".hull")).expect("manifest directory");
            std::fs::write(malformed.path().join(".hull/project.json"), "{")
                .expect("malformed manifest");
            assert!(matches!(
                data.import_project_folder(malformed.path().to_path_buf())
                    .await,
                PortableProjectFolderOutcome::InvalidDefinition
            ));
        });
    }

    fn write_definition(root: &std::path::Path, project: ProjectId, lead: SeatId, name: &str) {
        std::fs::create_dir_all(root.join(".hull")).expect("manifest directory");
        std::fs::write(root.join("instructions.md"), "Build safely.").expect("instruction file");
        let manifest = format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"{name}"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Builder","role":"builder","instructions":"instructions.md"}}]}}"#
        );
        std::fs::write(root.join(".hull/project.json"), manifest).expect("project manifest");
    }
}
