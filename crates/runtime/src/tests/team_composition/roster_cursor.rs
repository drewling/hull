use super::*;

#[tokio::test]
async fn project_list_seats_tool_follows_its_cursor_after_project_activity() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Roster pages")
        .unwrap();
    for index in 0..501 {
        store
            .create_seat(
                CommandId::new(),
                project,
                SeatId::new(),
                &format!("Seat {index}"),
                "worker",
            )
            .unwrap();
    }
    drop(store);

    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider { calls: None }),
        team_tools(project),
    );
    let first_call = ToolCall::new(
        ToolCallId::new(),
        "project.list_seats",
        serde_json::json!({}),
    )
    .unwrap();
    let first = crate::team_composition::list_project_seats(
        &runtime,
        project,
        &first_call,
        tokio_util::sync::CancellationToken::new(),
    )
    .await;
    let ToolOutcome::Success { content } = first else {
        panic!("first roster page should succeed: {first:?}");
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("first roster page should be text");
    };
    let first: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(first["seats"].as_array().unwrap().len(), 500);
    assert_eq!(first["truncated"], true);

    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission: MissionId::new(),
                name: "Unrelated activity".into(),
                goal: None,
                done_condition: None,
            },
        })
        .await
        .unwrap();
    let next_cursor = first["next_cursor"].clone();
    let second_call = ToolCall::new(
        ToolCallId::new(),
        "project.list_seats",
        serde_json::json!({"cursor": next_cursor}),
    )
    .unwrap();
    let second = crate::team_composition::list_project_seats(
        &runtime,
        project,
        &second_call,
        tokio_util::sync::CancellationToken::new(),
    )
    .await;
    let ToolOutcome::Success { content } = second else {
        panic!("continued roster page should succeed: {second:?}");
    };
    let ContentBlock::Text { text } = &content[0] else {
        panic!("continued roster page should be text");
    };
    let second: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(second["seats"].as_array().unwrap().len(), 1);
    assert_eq!(second["truncated"], false);
    assert!(second["next_cursor"].is_null());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
