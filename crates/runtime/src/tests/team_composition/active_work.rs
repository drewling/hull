use super::*;

#[tokio::test]
async fn project_active_work_tool_returns_current_project_tasks() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let lead = SeatId::new();
    let task = TaskId::new();
    let registration = ToolRegistration::project_list_active_work(project);
    assert_eq!(registration.schema().name, "project.list_active_work");
    assert_eq!(registration.project_scope(), Some(project));
    assert_eq!(registration.backend.requires_project_lead(), Some(project));
    assert!(crate::tool_schema::supported_host_tool_schema(
        &registration.schema().schema
    ));
    assert!(crate::tool_schema::tool_arguments_match(
        &registration.schema().schema,
        &serde_json::json!({})
    ));
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Active work lookup")
        .unwrap();
    store
        .ensure_project_lead(CommandId::new(), project, lead)
        .unwrap();
    store
        .create_seat(CommandId::new(), project, lead, "Lead", "lead")
        .unwrap();
    drop(store);

    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider { calls: None }),
        team_tools(project),
    );
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Review the project plan".into(),
            queue_item: QueueItemId::new(),
            owner: lead,
        })
        .await
        .unwrap();

    let outcome = crate::team_composition::list_project_active_work(
        &runtime,
        project,
        CancellationToken::new(),
    )
    .await;
    let ToolOutcome::Success { content } = outcome else {
        panic!("active work lookup should succeed: {outcome:?}");
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("active work lookup should return text");
    };
    let snapshot: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(snapshot["project"], project.to_string());
    assert_eq!(snapshot["items"][0]["task"], task.to_string());
    assert_eq!(snapshot["items"][0]["title"], "Review the project plan");

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
