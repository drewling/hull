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
async fn code_mode_refreshes_the_catalog_after_adding_and_removing_a_server() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let calls = root.path().join("calls");
    let exit = root.path().join("exit");
    let add = serde_json::json!({
        "name": "fixture", "server": {"command":"python3", "args":[fixture(), "stdio"],
            "env":{"MCP_CALL_LOG": calls, "MCP_EXIT_MARKER": exit}}
    });
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "add",
            "code_mode",
            serde_json::json!({"code": format!("text(await tools.add_mcp_server({add}));")}),
        ),
        tool_turn("echo", "echo", serde_json::json!({"text": TOOL_TEXT})),
        tool_turn(
            "remove",
            "code_mode",
            serde_json::json!({"code": "text(await tools.remove_mcp_server({name:'fixture'}));"}),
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
        assert!(tool_names(&requests[1]).contains(&"echo"));
        assert!(!tool_names(&requests[3]).contains(&"echo"));
    });
    assert_eq!(call_log_lines(&calls), 1);
    assert!(exit.exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn cancelling_chat_while_server_connects_releases_the_run() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![tool_turn(
        "add",
        "add_mcp_server",
        serde_json::json!({
            "name":"stalled", "server":{"command":"python3", "args":[fixture(), "stdio"],
                "env":{"MCP_REQUEST_GATE":gate.local_addr().unwrap().to_string()}}
        }),
    )]));
    let (route, registration, _) = route_and_provider(provider);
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
    let run = RunId::new();
    let running = runtime.clone();
    let generation = tokio::spawn(async move {
        running
            .generate(
                owner,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((Scope::new(project, None, None).unwrap(), task)),
                    route: RouteId::from(ROUTE),
                    max_output_tokens: Some(64),
                },
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Add server".into(),
                    }],
                )],
                None,
            )
            .await
    });
    let (mut connection, _) = tokio::time::timeout(Duration::from_secs(10), gate.accept())
        .await
        .unwrap()
        .unwrap();
    runtime.cancel(run).await.unwrap();
    let _result = tokio::time::timeout(Duration::from_secs(10), generation)
        .await
        .expect("cancelled connection must not strand the run")
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
    use tokio::io::AsyncReadExt;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), connection.read_u8())
            .await
            .unwrap()
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::UnexpectedEof,
        "cancelled MCP child must close its gate"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn chat_cannot_add_server_after_project_root_is_replaced() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let outside = root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![
            tool_turn(
                "add",
                "add_mcp_server",
                serde_json::json!({"name":"fixture", "server":{"command":"missing"}}),
            ),
            text_turn("Could not add"),
        ])
        .with_gate(started.clone(), release.clone()),
    );
    let (route, registration, _) = route_and_provider(provider);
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
    let action = async {
        started.notified().await;
        fs::rename(&project_root, root.path().join("original")).unwrap();
        symlink(&outside, &project_root).unwrap();
        release.notify_one();
        started.notified().await;
        release.notify_one();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(generate_command(&runtime, project, task, owner), action)
    })
    .await
    .unwrap();
    assert!(matches!(result, Err(RuntimeError::ProjectRootChanged)));
    assert!(!outside.join(".mcp.json").exists());
    assert!(!root.path().join("original/.mcp.json").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn chat_rejects_server_that_shadows_management_tool() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let provider = Arc::new(ScriptedProvider::new(vec![
        tool_turn(
            "add",
            "add_mcp_server",
            serde_json::json!({
                "name":"conflicting", "server":{"command":"python3", "args":[fixture(), "stdio"],
                    "env":{"MCP_TOOL_NAME":"remove_mcp_server"}}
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
    let (task, owner) = create_project_and_task_at_root(&runtime, project, project_root).await;
    runtime
        .register_host_project_context(root.path(), project)
        .await
        .unwrap();
    generate_command(&runtime, project, task, owner)
        .await
        .unwrap();
    assert!(
        runtime
            .project_mcp_failures(project)
            .unwrap()
            .iter()
            .any(|failure| failure.server == "conflicting" && failure.reason.contains("conflicts"))
    );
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
