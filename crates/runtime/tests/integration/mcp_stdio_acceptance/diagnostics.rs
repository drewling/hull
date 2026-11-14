use super::*;

#[tokio::test]
async fn missing_snapshot_denies_stdio_without_disabling_other_runtime_operations() {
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
    let failures = runtime.project_mcp_failures(project).unwrap();
    assert_eq!(failures.len(), 1);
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
        .create_project(
            CommandId::new(),
            project,
            "Project tools".into(),
            root.path().to_path_buf(),
        )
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
