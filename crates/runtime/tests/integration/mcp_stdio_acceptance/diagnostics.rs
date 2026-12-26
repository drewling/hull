use super::*;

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
            program: "python3".into(),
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
    let runtime = mcp_runtime(root.path(), provider.clone(), vec![registration]).await;
    crate::tell_seat(&runtime, runtime.hull_seat_id(), RunId::new(), "Call echo").await;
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
