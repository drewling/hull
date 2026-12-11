use super::*;
use hull_runtime::{HostMcpRecordedStatus, open_project_free_host_runtime};

pub(super) fn write_private_registry(data: &Path, registry: &serde_json::Value) {
    let guard = hull_store::prepare_data_root(data).unwrap();
    let directory = guard.try_clone_directory().unwrap();
    let file = hull_store::PrivateDataFile::new(&directory, "mcp.json").unwrap();
    let lock = file.lock("fixture.lock").unwrap();
    let snapshot = lock.snapshot(1).unwrap();
    lock.replace(&snapshot, &serde_json::to_vec(registry).unwrap())
        .unwrap();
}

/// A host server tool named like a Hull tool cannot shadow it: Hull offers it as
/// `mcp__<server>__<tool>`, and a call by that name reaches the server.
#[tokio::test]
async fn a_host_mcp_tool_named_like_a_hull_tool_is_prefixed_and_callable() {
    let root = tempfile::tempdir().unwrap();
    let calls = root.path().join("calls");
    let registration = McpServerRegistration::host_stdio(
        "fixture",
        auth_hash(b"fixture"),
        StdioServer {
            program: FIXTURE_PYTHON.into(),
            arguments: vec![fixture().into_os_string(), OsString::from("stdio")],
            working_directory: root.path().to_path_buf(),
            environment: vec![
                ("MCP_CALL_LOG".into(), calls.clone().into_os_string()),
                ("MCP_TOOL_NAME".into(), "github_skill_install".into()),
            ],
        },
    );
    let prefixed = "mcp__fixture__github_skill_install";
    let provider = calling_provider(prefixed, TOOL_TEXT);
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::open_with_mcp_servers(
        root.path(),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
        Some(shell_environment(root.path()).await),
    )
    .await
    .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                execution: hull_runtime::SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from(ROUTE),
                    max_output_tokens: Some(64),
                },
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Call the fixture tool".into(),
                    }],
                ),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    provider.requests(|requests| {
        assert!(offers_in_code_mode(&requests[0], prefixed));
        assert!(!offers_in_code_mode(&requests[0], "github_skill_install"));
    });
    assert!(observe_second_request(&provider).saw_correlated_success);
    assert_eq!(call_log_lines(&calls), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn hull_and_project_seats_share_one_host_mcp_session() {
    let root = tempfile::tempdir().unwrap();
    let start = root.path().join("started");
    let calls = root.path().join("calls");
    let exit = root.path().join("exit");
    let registration = McpServerRegistration::host_stdio(
        "fixture",
        auth_hash(b"fixture"),
        StdioServer {
            program: FIXTURE_PYTHON.into(),
            arguments: vec![fixture().into_os_string(), OsString::from("stdio")],
            working_directory: root.path().to_path_buf(),
            environment: vec![
                ("MCP_START_MARKER".into(), start.clone().into_os_string()),
                ("MCP_CALL_LOG".into(), calls.clone().into_os_string()),
                ("MCP_EXIT_MARKER".into(), exit.clone().into_os_string()),
            ],
        },
    );
    let provider = mcp_provider(TOOL_TEXT);
    let (route, provider_registration, _) = route_and_provider(provider.clone());
    let runtime = Runtime::open_with_mcp_servers(
        root.path(),
        vec![route],
        vec![provider_registration],
        vec![],
        vec![registration],
        Some(shell_environment(root.path()).await),
    )
    .await
    .unwrap();
    runtime
        .send_to_seat_with_cancellation(
            hull_runtime::DeliverSeatMessageInput {
                seat: runtime.hull_seat_id(),
                execution: hull_runtime::SeatMessageExecution {
                    run: RunId::new(),
                    work: None,
                    route: RouteId::from(ROUTE),
                    max_output_tokens: Some(64),
                },
                message: Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Call echo".into(),
                    }],
                ),
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap()
        .wait_for_completion()
        .await
        .unwrap();
    for folder in ["one", "two"] {
        let project = ProjectId::new();
        let (task, owner) =
            create_project_and_task_at_root(&runtime, project, root.path().join(folder)).await;
        runtime
            .register_host_project_context(root.path(), project)
            .await
            .unwrap();
        generate_command(&runtime, project, task, owner)
            .await
            .unwrap();
    }
    provider.requests(|requests| {
        let [hull, hull_result, first, first_result, second, second_result] = requests else { panic!("expected three complete calls") };
        for request in [hull, first, second] {
            assert!(offers_in_code_mode(request, ECHO));
        }
        for request in [hull_result, first_result, second_result] {
            assert!(request.messages.iter().flat_map(Message::content).any(|block| matches!(block,
                ContentBlock::ToolResult(result) if matches!(result.outcome(), ToolOutcome::Success { content }
                    if content.iter().any(|block| matches!(block, ContentBlock::Text { text } if text == TOOL_TEXT))))));
        }
    });
    assert_eq!(call_log_lines(&calls), 3);
    assert_eq!(call_log_lines(&start), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert!(exit.exists());
}

#[tokio::test]
async fn an_http_server_that_answers_401_is_listed_as_needing_sign_in() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let auth_log = root.path().join("auth.log");
    let (_child, endpoint) = start_http_fixture(
        &root.path().join("calls"),
        None,
        &[
            ("MCP_EXPECT_BEARER", Path::new("secret")),
            ("MCP_AUTH_LOG", &auth_log),
        ],
    )
    .await;
    let registry =
        serde_json::json!({"mcpServers": {"granola": {"type": "http", "url": endpoint}}});
    write_private_registry(&data, &registry);

    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;

    let rows = runtime.host_mcp_servers().await.unwrap();
    assert_eq!(rows[0].status, HostMcpRecordedStatus::NeedsSignIn);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn testing_a_host_server_lists_tools_without_changing_its_status() {
    use hull_runtime::{HostMcpTestFailure, HostMcpTestResult};
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let registry = serde_json::json!({"mcpServers": {
        "fixture": {
            "command": FIXTURE_PYTHON, "args": [fixture(), "stdio"], "cwd": root.path(),
            "enabled": false
        },
        "missing": {"command": "hull-no-such-program", "cwd": root.path()},
        "broken": {"type": "http"}
    }});
    write_private_registry(&data, &registry);
    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let before = runtime.host_mcp_servers().await.unwrap();
    let test = |name: &str| runtime.test_host_mcp_server(name.into());
    assert_eq!(
        test("fixture").await.unwrap(),
        HostMcpTestResult::Connected(vec!["echo".into()])
    );
    assert_eq!(
        test("missing").await.unwrap(),
        HostMcpTestResult::Failed(HostMcpTestFailure::CommandNotFound(
            "hull-no-such-program".into()
        ))
    );
    assert_eq!(
        test("broken").await.unwrap(),
        HostMcpTestResult::Failed(HostMcpTestFailure::InvalidConfig)
    );
    assert_eq!(runtime.host_mcp_servers().await.unwrap(), before);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
