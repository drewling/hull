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
        .create_task(
            CommandId::new(),
            project,
            task,
            "dynamic".into(),
            QueueItemId::new(),
            added,
        )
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

async fn add_large_team(runtime: &Runtime, project: ProjectId, added: SeatId) {
    runtime
        .create_seat(
            CommandId::new(),
            project,
            added,
            "Lead".into(),
            "worker".into(),
        )
        .await
        .unwrap();
    for index in 0..499 {
        runtime
            .create_seat(
                CommandId::new(),
                project,
                SeatId::new(),
                format!("Teammate {index}"),
                "worker".into(),
            )
            .await
            .unwrap();
    }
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
            .create_task(
                CommandId::new(),
                project,
                task,
                source_state.into(),
                QueueItemId::new(),
                lead,
            )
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
