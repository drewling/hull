use super::*;
use std::sync::Arc;

#[tokio::test]
async fn dynamic_seat_runs_in_large_team_without_manifest_while_imported_seat_keeps_pin() {
    let data = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        data.path(),
        Arc::new(ScriptedProvider::new(vec![durable_answer()])),
    );
    let project = ProjectId::new();
    let lead = SeatId::new();
    std::fs::create_dir_all(project_root.path().join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.path().join("roles")).unwrap();
    std::fs::write(
        project_root.path().join("roles/lead.md"),
        "Lead instructions",
    )
    .unwrap();
    let manifest = format!(
        r#"{{"version":1,"project":{{"id":"{project}","name":"Portable project"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"roles/lead.md"}}]}}"#
    );
    std::fs::write(project_root.path().join(".hull/project.json"), manifest).unwrap();
    runtime
        .import_project_folder(project_root.path().to_path_buf())
        .await
        .unwrap()
        .unwrap();
    let added = SeatId::new();
    add_large_team(&runtime, project, added).await;
    std::fs::remove_file(project_root.path().join(".hull/project.json")).unwrap();
    std::fs::write(
        project_root.path().join("roles/lead.md"),
        "Changed instructions",
    )
    .unwrap();
    let task = TaskId::new();
    runtime
        .create_task(project, task, "dynamic".into(), added)
        .await
        .unwrap();
    let result = generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        added,
        MessageId::new(),
        "Start work",
        Some(32),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_imported_source_unavailable(&runtime, project, lead, project_root.path()).await;
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn manifest_formatting_change_reimports_as_unchanged() {
    let data = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(data.path());
    let project = ProjectId::new();
    let lead = SeatId::new();
    std::fs::create_dir_all(project_root.path().join(".hull")).unwrap();
    std::fs::write(project_root.path().join("lead.md"), "Lead instructions").unwrap();
    let manifest = format!(
        r#"{{"version":1,"project":{{"id":"{project}","name":"Portable"}},"project_lead_seat_id":"{lead}","seats":[{{"id":"{lead}","name":"Lead","role":"lead","instructions":"lead.md"}}]}}"#
    );
    let path = project_root.path().join(".hull/project.json");
    std::fs::write(&path, &manifest).unwrap();
    let first = runtime
        .import_project_folder(project_root.path().to_path_buf())
        .await
        .unwrap()
        .unwrap();
    assert!(first.created);
    let value: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    let second = runtime
        .import_project_folder(project_root.path().to_path_buf())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.project, project);
    assert!(!second.created);
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn invalid_portable_graphs_report_invalid_without_creating_a_project() {
    let data = tempfile::tempdir().unwrap();
    let project_root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(data.path());
    let project = ProjectId::new();
    let lead = SeatId::new();
    std::fs::create_dir_all(project_root.path().join(".hull")).unwrap();
    std::fs::write(project_root.path().join("lead.md"), "Lead instructions").unwrap();
    let valid = serde_json::json!({
        "version": 1,
        "project": {"id": project, "name": "Portable"},
        "project_lead_seat_id": lead,
        "seats": [{"id": lead, "name": "Lead", "role": "lead", "instructions": "lead.md"}]
    });
    let mut unknown_lead = valid.clone();
    unknown_lead["project_lead_seat_id"] = serde_json::json!(SeatId::new());
    let mut duplicate_seat = valid.clone();
    duplicate_seat["seats"] = serde_json::json!([valid["seats"][0], valid["seats"][0]]);
    let mut unknown_member = valid.clone();
    unknown_member["pods"] = serde_json::json!([{
        "id": hull_core::PodId::new(), "name": "Core", "members": [SeatId::new()]
    }]);
    let mut invalid_and_missing = unknown_lead.clone();
    invalid_and_missing["seats"][0]["instructions"] = serde_json::json!("missing.md");
    let mut blank_project = valid;
    blank_project["project"]["name"] = serde_json::json!(" ");
    for (manifest, missing) in [
        (unknown_lead, false),
        (duplicate_seat, false),
        (unknown_member, false),
        (blank_project, false),
        (invalid_and_missing, true),
    ] {
        std::fs::write(
            project_root.path().join(".hull/project.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let result = runtime
            .import_project_folder(project_root.path().to_path_buf())
            .await;
        assert!(matches!(
            (missing, result),
            (
                false,
                Err(crate::ProjectFolderImportError::Definition(
                    crate::ProjectDefinitionError::Invalid
                ))
            ) | (
                true,
                Err(crate::ProjectFolderImportError::Definition(
                    crate::ProjectDefinitionError::InvalidReference
                ))
            )
        ));
        let page = runtime.list_projects(0, 10).await.unwrap();
        assert!(page.projects.is_empty());
    }
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn unrelated_source_metadata_does_not_block_a_seats_valid_instructions() {
    let data = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        data.path(),
        Arc::new(ScriptedProvider::new(vec![durable_answer()])),
    );
    let project = ProjectId::new();
    let lead = SeatId::new();
    let mission = hull_core::MissionId::new();
    std::fs::create_dir_all(root.path().join(".hull")).unwrap();
    std::fs::write(root.path().join("lead.md"), "Lead instructions").unwrap();
    std::fs::write(root.path().join("mission.md"), "Mission spec").unwrap();
    let manifest = serde_json::json!({
        "version": 1, "project": {"id": project, "name": "Portable"},
        "project_lead_seat_id": lead,
        "seats": [{"id": lead, "name": "Lead", "role": "lead", "instructions": "lead.md"}],
        "missions": [{"id": mission, "name": "Mission", "spec": "mission.md"}]
    });
    std::fs::write(
        root.path().join(".hull/project.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    runtime
        .import_project_folder(root.path().to_path_buf())
        .await
        .unwrap()
        .unwrap();
    let connection = rusqlite::Connection::open(data.path().join("store.sqlite")).unwrap();
    connection.execute(
        "UPDATE portable_definition_sources SET content_hash='damaged' WHERE project_id=?1 AND entity_kind='mission' AND entity_id=?2",
        rusqlite::params![project.to_string(), mission.to_string()],
    ).unwrap();
    let task = TaskId::new();
    runtime
        .create_task(project, task, "Work".into(), lead)
        .await
        .unwrap();
    let result = generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::of_project(project),
        lead,
        MessageId::new(),
        "Start work",
        Some(32),
    )
    .await;
    assert!(
        result.is_ok(),
        "valid seat source should remain usable: {result:?}"
    );
    let preserved: String = connection.query_row(
        "SELECT content_hash FROM portable_definition_sources WHERE project_id=?1 AND entity_kind='mission' AND entity_id=?2",
        rusqlite::params![project.to_string(), mission.to_string()], |row| row.get(0),
    ).unwrap();
    assert_eq!(preserved, "damaged");
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}

async fn add_large_team(runtime: &Runtime, project: ProjectId, added: SeatId) {
    runtime
        .create_seat(project, added, "Lead".into(), "worker".into())
        .await
        .unwrap();
    runtime
        .store_change_with_team_definition(
            project,
            Some(project),
            None,
            crate::team_definition_file::ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
            move |store| {
                for index in 0..499 {
                    store.create_seat(project, SeatId::new(), &format!("Teammate {index}"), "worker")?;
                }
                Ok(())
            },
        )
        .await
        .unwrap();
}

async fn assert_imported_source_unavailable(
    runtime: &Runtime,
    project: ProjectId,
    lead: SeatId,
    project_root: &std::path::Path,
) {
    for source_state in ["changed", "missing"] {
        if source_state == "missing" {
            std::fs::remove_file(project_root.join("roles/lead.md")).unwrap();
        }
        let task = TaskId::new();
        runtime
            .create_task(project, task, source_state.into(), lead)
            .await
            .unwrap();
        let result = generate_command(
            runtime,
            CommandId::new(),
            RunId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            lead,
            MessageId::new(),
            "Start work",
            Some(32),
        )
        .await;
        assert!(matches!(
            result,
            Err(RuntimeError::ContextSourceUnavailable)
        ));
    }
}
