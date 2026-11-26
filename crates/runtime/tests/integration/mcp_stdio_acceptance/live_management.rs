use super::*;

#[tokio::test]
async fn chat_adds_calls_and_removes_server_without_reopening_project() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let config_path = project_root.join(".mcp.json");
    fs::write(&config_path, r#"{"other":{"preserved":true},"mcpServers":{"existing":{"type":"invalid","credential":"keep"}}}"#).unwrap();
    let calls = root.path().join("calls");
    let exit = root.path().join("exit");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "add",
            "add_mcp_server",
            serde_json::json!({
                "name": "fixture", "server": {"command":"python3", "args":[fixture(), "stdio"],
                    "env":{"MCP_CALL_LOG": calls, "MCP_EXIT_MARKER": exit}}
            }),
        ),
        tool_turn("echo", "echo", serde_json::json!({"text": TOOL_TEXT})),
        tool_turn(
            "remove",
            "remove_mcp_server",
            serde_json::json!({"name":"fixture"}),
        ),
        text_turn("Done"),
    ]));
    let (route, registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![registration],
        vec![],
        Some(shell_environment(root.path()).await),
    )
    .unwrap();
    let project = ProjectId::new();
    let (task, owner) = create_project_and_task_at_root(&runtime, project, project_root).await;
    runtime
        .register_host_project_context(root.path(), project)
        .await
        .unwrap();
    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();
    provider.requests(|requests| {
        assert!(
            tool_names(&requests[1]).contains(&"echo"),
            "new server must be visible on the next model call"
        );
        assert!(
            !tool_names(&requests[3]).contains(&"echo"),
            "removed server must leave the catalog"
        );
    });
    assert_eq!(call_log_lines(&calls), 1);
    assert!(exit.exists(), "removed MCP child must be closed");
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(config_path).unwrap()).unwrap();
    assert_eq!(config["other"]["preserved"], true);
    assert_eq!(config["mcpServers"]["existing"]["credential"], "keep");
    assert!(config["mcpServers"].get("fixture").is_none());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn chat_reports_a_saved_server_that_cannot_connect() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "add",
            "add_mcp_server",
            serde_json::json!({
                "name":"broken", "server":{"command":root.path().join("missing")}
            }),
        ),
        text_turn("Could not connect"),
    ]));
    let (route, registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![registration],
        vec![],
        Some(shell_environment(root.path()).await),
    )
    .unwrap();
    let project = ProjectId::new();
    let (task, owner) =
        create_project_and_task_at_root(&runtime, project, project_root.clone()).await;
    runtime
        .register_host_project_context(root.path(), project)
        .await
        .unwrap();
    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();
    provider.requests(|requests| {
        assert!(requests[1].messages.iter().flat_map(Message::content).any(|block|
            matches!(block, ContentBlock::ToolResult(result) if matches!(result.outcome(),
                ToolOutcome::Error { message, .. } if message.contains("saved") && message.contains("could not connect")))));
    });
    assert!(
        fs::read_to_string(project_root.join(".mcp.json"))
            .unwrap()
            .contains("broken")
    );
    assert!(
        runtime
            .project_mcp_failures(project)
            .unwrap()
            .iter()
            .any(|failure| failure.server == "broken")
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
