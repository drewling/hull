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
        let Some(guard) = self.tracker.begin_when_available().await else {
            return PortableProjectFolderOutcome::Unavailable;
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
            let data = RuntimeProjectData::for_test(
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

    #[test]
    fn opening_a_folder_waits_for_a_free_read_slot_and_a_stopped_host_is_unavailable() {
        let root = tempfile::tempdir().expect("temporary data root");
        let mut host =
            crate::runtime_data::test_support::start_test_host(root.path().to_path_buf())
                .expect("host");
        let data = crate::runtime_data::test_support::create_host_project(&host);
        let folder = tempfile::tempdir().expect("portable project folder");
        write_definition(
            folder.path(),
            ProjectId::new(),
            SeatId::new(),
            "Waiting project",
        );
        let held: Vec<_> = (0..super::super::MAX_ACTIVE_READS)
            .map(|_| {
                super::super::tests::block_on_without_tokio(data.tracker.begin_when_available())
                    .expect("open tracker")
            })
            .collect();
        let imported = super::super::tests::block_on_without_tokio(async {
            let mut import = Box::pin(data.import_project_folder(folder.path().to_path_buf()));
            // A full read queue is waited out, not shown as "Could not open".
            assert!(
                futures_util::future::poll_immediate(&mut import)
                    .await
                    .is_none()
            );
            drop(held);
            import.await
        });
        assert!(matches!(
            imported,
            PortableProjectFolderOutcome::Imported(_)
        ));
        host.shutdown_and_join();
        let refused = super::super::tests::block_on_without_tokio(
            data.import_project_folder(folder.path().to_path_buf()),
        );
        assert!(matches!(refused, PortableProjectFolderOutcome::Unavailable));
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
