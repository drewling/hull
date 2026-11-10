use super::*;
use hull_runtime::testing::{ScriptedProvider, text_turn, tool_turn};

fn tool_send_route() -> Route {
    Route::new(
        RouteId::from("cli-tool-send-route"),
        ProviderId::from("cli-tool-send-provider"),
        "https://example.invalid",
        "cli-tool-send-model",
        None,
    )
}

#[tokio::test]
async fn plain_seat_send_completes_a_project_tool_call() {
    let directory = TempDir::new().unwrap();
    let project_root = directory.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(
        project_root.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\n",
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "plain-send-list-dir",
            "project.list_dir",
            serde_json::json!({"path": "."}),
        ),
        text_turn("directory listed"),
    ]));
    let runtime = Runtime::new_with_tools(
        Store::open(directory.path().join("hull.sqlite")).unwrap(),
        directory.path().join("artifacts"),
        vec![tool_send_route()],
        vec![ProviderRegistration {
            id: ProviderId::from("cli-tool-send-provider"),
            name: "CLI tool-send provider".into(),
            adapter: provider.clone(),
        }],
        vec![ToolRegistration::project_list_dir(
            project,
            project_root.clone(),
        )],
    )
    .unwrap();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Plain send tool call".into(),
            root: project_root,
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "implementer".into(),
        })
        .await
        .unwrap();
    let seat_argument = serde_json::to_value(seat)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned();
    let command = parse_args(&[
        "seat".into(),
        seat_argument,
        "send".into(),
        "--route".into(),
        "cli-tool-send-route".into(),
        "--source".into(),
        "Cargo.toml".into(),
        "List the project directory".into(),
        "--json".into(),
    ])
    .unwrap();
    let result = cli::execute(
        &runtime,
        project,
        &directory.path().join("artifacts"),
        &command.command,
    )
    .await
    .unwrap();

    assert_eq!(result["completed"], true);
    assert_tool_round_trip(&provider);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn assert_tool_round_trip(provider: &ScriptedProvider) {
    provider.requests(|requests| {
        assert_eq!(requests.len(), 2);
        assert!(
            requests[0]
                .tools
                .iter()
                .any(|schema| schema.name == "project.list_dir")
        );
        assert!(
            requests[1]
                .messages
                .iter()
                .flat_map(Message::content)
                .any(|block| {
                    matches!(block, ContentBlock::ToolResult(result) if matches!(
                        result.outcome(),
                        hull_core::ToolOutcome::Success { content }
                            if content.iter().any(|block| matches!(
                                block,
                                ContentBlock::Text { text } if text.contains("Cargo.toml")
                            ))
                    ))
                })
        );
    });
}
