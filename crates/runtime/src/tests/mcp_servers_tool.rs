use super::*;

fn outcomes(request: &RecordedRequest) -> Vec<ToolOutcome> {
    request
        .messages
        .iter()
        .flat_map(Message::content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
            _ => None,
        })
        .collect()
}

fn text(outcome: &ToolOutcome) -> &str {
    let ToolOutcome::Success { content } = outcome else {
        panic!("expected success, got {outcome:?}")
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        panic!("expected one text block")
    };
    text
}

fn error_code(outcome: &ToolOutcome) -> &str {
    let ToolOutcome::Error { code, .. } = outcome else {
        panic!("expected error, got {outcome:?}")
    };
    code
}

#[tokio::test]
async fn hull_chat_adds_an_mcp_server_and_a_seat_cannot_duplicate_or_remove_it_stale() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing-figcraft-server");
    let add = serde_json::json!({
        "action": "add",
        "name": "figcraft",
        "transport": "stdio",
        "command": missing,
        "args": ["--stdio"],
        "env": {"FIGCRAFT_TOKEN": "literal-secret-value"}
    });
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn("hull-add", "mcp_servers", add.clone()),
        text_turn("added"),
        tool_turn("seat-duplicate", "mcp_servers", add),
        tool_turn(
            "seat-stale-remove",
            "mcp_servers",
            serde_json::json!({
                "action": "remove",
                "name": "figcraft",
                "revision": ContentHash::sha256(b"stale").to_string()
            }),
        ),
        tool_turn(
            "seat-list",
            "mcp_servers",
            serde_json::json!({"action": "list"}),
        ),
        text_turn("done"),
    ]));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        root.path(),
        root.path(),
        provider.clone(),
        Vec::new(),
    )
    .await;

    let hull = runtime
        .send_to_seat_with_cancellation(
            crate::DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "find and add the figcraft mcp to hull".into(),
                    }],
                ),
                execution: crate::SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from("scripted-route"),
                    max_output_tokens: Some(64),
                },
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    hull.admitted.await.unwrap().unwrap();
    hull.completion.await.unwrap().unwrap();

    let servers = runtime.host_mcp_servers().await.unwrap();
    let [server] = servers.as_slice() else {
        panic!("expected the added server, got {servers:?}")
    };
    assert_eq!(server.name, "figcraft");
    assert_eq!(server.transport, crate::HostMcpTransport::Stdio);
    assert!(server.enabled && server.fields.command && server.fields.env);
    let registry = std::fs::read(root.path().join("mcp.json")).unwrap();

    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    generate_command(
        &runtime,
        CommandId::new(),
        RunId::new(),
        task,
        Scope::new(project, None, None).unwrap(),
        seat,
        MessageId::new(),
        "add figcraft again",
        Some(64),
    )
    .await
    .unwrap();

    assert_eq!(
        std::fs::read(root.path().join("mcp.json")).unwrap(),
        registry
    );
    assert_eq!(runtime.host_mcp_servers().await.unwrap(), servers);
    provider.requests(|requests| {
        assert_eq!(requests.len(), 6);
        for request in [&requests[0], &requests[2]] {
            assert!(request.tools.iter().any(|tool| tool.name == "mcp_servers"));
        }
        let [added] = outcomes(&requests[1]).try_into().unwrap();
        let [duplicate, stale, listed] = outcomes(&requests[5]).try_into().unwrap();
        assert!(text(&added).contains("\"figcraft\""));
        assert_eq!(error_code(&duplicate), "mcp_registry_changed");
        assert_eq!(error_code(&stale), "mcp_registry_changed");
        let listed: serde_json::Value = serde_json::from_str(text(&listed)).unwrap();
        assert_eq!(listed[0]["name"], "figcraft");
        assert_eq!(listed[0]["revision"], server.revision);
        for result in [text(&added), &listed.to_string()] {
            assert!(!result.contains("literal-secret-value"));
            assert!(!result.contains("missing-figcraft-server"));
        }
    });
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
