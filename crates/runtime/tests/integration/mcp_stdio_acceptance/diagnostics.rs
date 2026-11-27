use super::*;

#[tokio::test]
async fn project_home_reports_scoped_mcp_failure_even_when_roster_is_unavailable() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let calls = root.path().join("calls");
    let registration = stdio_registration(
        project,
        root.path(),
        &calls,
        &root.path().join("exit"),
        None,
    );
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        vec![registration],
        None,
    )
    .await
    .unwrap();
    let home = runtime.project_home_snapshot(project, 10, false).await;
    assert!(home.roster.is_err());
    let failures = home.mcp_failures.unwrap();
    assert_eq!(failures.len(), 1);
    let other_home = runtime
        .project_home_snapshot(ProjectId::new(), 10, false)
        .await;
    assert!(other_home.mcp_failures.unwrap().is_empty());
    assert!(
        failures[0]
            .reason
            .contains("login shell environment unavailable")
    );
    assert!(!calls.exists());
    assert!(
        runtime
            .list_projects(0, 10)
            .await
            .unwrap()
            .projects
            .is_empty()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn direct_registration_rejects_mcp_management_name_collision() {
    let root = tempfile::tempdir().unwrap();
    let server = StdioServer {
        program: "python3".into(),
        arguments: vec![fixture().into_os_string(), OsString::from("stdio")],
        working_directory: root.path().to_path_buf(),
        environment: vec![("MCP_TOOL_NAME".into(), "add_mcp_server".into())],
    };
    let project = ProjectId::new();
    let registration =
        McpServerRegistration::stdio(project, "fixture", auth_hash(b"fixture"), server);
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
        vec![],
        vec![registration],
        Some(shell_environment(root.path()).await),
    )
    .await
    .unwrap();
    assert!(
        runtime
            .project_mcp_failures(project)
            .unwrap()
            .iter()
            .any(|failure| failure.server == "fixture" && failure.reason.contains("conflicts"))
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_registration_rejects_server_tools_named_like_mcp_management() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let config = serde_json::json!({"mcpServers": {
        "add": {"command":"python3", "args":[fixture(), "stdio"], "env":{"MCP_TOOL_NAME":"add_mcp_server"}},
        "remove": {"command":"python3", "args":[fixture(), "stdio"], "env":{"MCP_TOOL_NAME":"remove_mcp_server"}},
        "install": {"command":"python3", "args":[fixture(), "stdio"], "env":{"MCP_TOOL_NAME":"github_skill_install"}}
    }});
    fs::write(
        root.path().join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let runtime = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
        vec![],
        Some(shell_environment(root.path()).await),
    )
    .unwrap();
    runtime
        .create_project(project, "Project".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .register_host_project_context(root.path(), project)
        .await
        .unwrap();
    let failures = runtime.project_mcp_failures(project).unwrap();
    for name in ["add", "remove", "install"] {
        assert!(
            failures
                .iter()
                .any(|failure| failure.server == name && failure.reason.contains("conflicts"))
        );
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_registration_reports_collision_with_an_existing_project_tool() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let project = ProjectId::new();
    let config = serde_json::json!({"mcpServers": {"conflicting": {
        "command": "python3", "args": [fixture(), "stdio"],
        "env": {"MCP_EXIT_MARKER": root.path().join("conflicting-exit")}
    }}});
    fs::write(
        root.path().join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let installed = stdio_registration(
        project,
        root.path(),
        &root.path().join("calls"),
        &root.path().join("installed-exit"),
        None,
    );
    let runtime = Runtime::new_with_mcp_servers(
        Store::open(data.join("hull.sqlite")).unwrap(),
        data.join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        vec![installed],
        Some(shell_environment(root.path()).await),
    )
    .await
    .unwrap();
    runtime
        .create_project(project, "Project tools".into(), root.path().to_path_buf())
        .await
        .unwrap();
    runtime
        .register_host_project_context(&data, project)
        .await
        .unwrap();
    let failures = runtime.project_mcp_failures(project).unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].server, "conflicting");
    assert!(failures[0].reason.contains("conflicts"));
    assert!(root.path().join("conflicting-exit").exists());
    assert!(!root.path().join("installed-exit").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert!(root.path().join("installed-exit").exists());
}
