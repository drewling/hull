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
    let lead_task = TaskId::new();
    runtime
        .create_task(
            CommandId::new(),
            project,
            lead_task,
            "lead".into(),
            QueueItemId::new(),
            lead,
        )
        .await
        .unwrap();
    let result = generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        lead_task,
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
    std::fs::remove_file(project_root.path().join("roles/lead.md")).unwrap();
    let missing_task = TaskId::new();
    runtime
        .create_task(
            CommandId::new(),
            project,
            missing_task,
            "missing".into(),
            QueueItemId::new(),
            lead,
        )
        .await
        .unwrap();
    let result = generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        missing_task,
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
    runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
}
