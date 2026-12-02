use super::*;
use hull_runtime::{
    HostMcpImportAction, HostMcpImportClassification, HostMcpImportDecision, HostMcpRecordedStatus,
    HostMcpTransport, open_project_free_host_runtime,
};

#[tokio::test]
async fn host_registry_registration_does_not_require_a_selected_project() {
    let root = tempfile::tempdir().unwrap();
    let start = root.path().join("host-started");
    let exit = root.path().join("host-exit");
    let registry = serde_json::json!({"mcpServers": {
        "healthy": {"command":"python3", "args":[fixture(), "stdio"], "cwd":root.path(),
                    "env":{"MCP_START_MARKER": start, "MCP_EXIT_MARKER": exit, "PRIVATE_TOKEN":"private-value"}},
        "invalid": {"type":"sse", "url":"https://mcp.example/private", "headers":{"Authorization":"Bearer private-header"}},
        "disabled": {"command":"unused", "cwd":root.path(), "enabled":false}
    }});
    fs::write(
        root.path().join("mcp.json"),
        serde_json::to_vec(&registry).unwrap(),
    )
    .unwrap();
    let runtime = open_project_free_host_runtime(root.path(), shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    assert!(
        runtime
            .list_projects(0, 10)
            .await
            .unwrap()
            .projects
            .is_empty()
    );
    let rows = runtime.host_mcp_servers().await.unwrap();
    let row = |name| rows.iter().find(|item| item.name == name).unwrap();
    assert_eq!(row("healthy").status, HostMcpRecordedStatus::Registered);
    assert_eq!(row("healthy").transport, HostMcpTransport::Stdio);
    assert!(row("healthy").fields.env);
    assert_eq!(row("invalid").status, HostMcpRecordedStatus::Skipped);
    assert_eq!(row("disabled").status, HostMcpRecordedStatus::NotObserved);
    assert!(!row("disabled").enabled);
    let debug = format!("{rows:?}");
    for value in ["private-value", "mcp.example", "private-header"] {
        assert!(!debug.contains(value));
    }
    assert_eq!(call_log_lines(&start), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert!(exit.exists());
}

#[tokio::test]
async fn project_configuration_starts_only_after_explicit_import() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let project_root = root.path().join("project");
    for directory in [&data, &project_root] {
        fs::create_dir(directory).unwrap();
    }
    let start = root.path().join("project-started");
    let path = project_root.join(".mcp.json");
    let config = serde_json::json!({"mcpServers": {
        "selected": {"command":"python3", "args":[fixture(), "stdio"], "env":{"MCP_START_MARKER":start}},
        "unselected": {"command":"python3", "args":[fixture(), "stdio"], "env":{"MCP_START_MARKER":start}},
        "invalid": 42,
        "invalid_type": {"type":42, "command":"python3"},
        "null_type": {"type":null, "command":"python3", "cwd":project_root}
    }});
    let original = serde_json::to_vec(&config).unwrap();
    fs::write(&path, &original).unwrap();
    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let project = ProjectId::new();
    runtime
        .create_project(project, "Explicit import".into(), project_root)
        .await
        .unwrap();
    runtime
        .register_host_project_context(&data, project)
        .await
        .unwrap();
    assert!(runtime.host_mcp_servers().await.unwrap().is_empty());
    assert!(!start.exists());
    let preview = runtime.preview_project_mcp_import(project).await.unwrap();
    for name in ["invalid", "invalid_type"] {
        assert!(preview.entries.iter().any(|entry| entry.name == name
            && entry.classification == HostMcpImportClassification::Invalid
            && entry.transport == HostMcpTransport::Unknown));
    }
    for name in ["selected", "null_type"] {
        assert!(preview.entries.iter().any(|entry| entry.name == name
            && entry.classification == HostMcpImportClassification::New
            && entry.transport == HostMcpTransport::Stdio));
    }
    assert!(!start.exists());
    runtime
        .confirm_project_mcp_import(
            preview.token,
            vec![HostMcpImportDecision {
                source_name: "selected".into(),
                action: HostMcpImportAction::Import,
            }],
        )
        .await
        .unwrap();
    let rows = runtime.host_mcp_servers().await.unwrap();
    let [row] = rows.as_slice() else {
        panic!("only the selected entry should be imported")
    };
    assert_eq!(row.name, "selected");
    assert_eq!(row.status, HostMcpRecordedStatus::Registered);
    assert_eq!(call_log_lines(&start), 1);
    assert_eq!(fs::read(path).unwrap(), original);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn invalid_project_source_does_not_break_context_or_reuse_an_old_preview() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let project_root = root.path().join("project");
    fs::create_dir(&data).unwrap();
    fs::create_dir(&project_root).unwrap();
    let path = project_root.join(".mcp.json");
    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let project = ProjectId::new();
    runtime
        .create_project(project, "Broken import source".into(), project_root)
        .await
        .unwrap();
    assert!(
        runtime
            .preview_project_mcp_import(project)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    let original = br#"{"mcpServers":{"fixture":{"command":"unused","enabled":false}}}"#;
    fs::write(&path, original).unwrap();
    let token = runtime
        .preview_project_mcp_import(project)
        .await
        .unwrap()
        .token;
    fs::write(&path, b"{").unwrap();
    runtime
        .register_host_project_context(&data, project)
        .await
        .unwrap();
    assert!(runtime.preview_project_mcp_import(project).await.is_err());
    fs::write(&path, original).unwrap();
    assert!(
        runtime
            .confirm_project_mcp_import(
                token,
                vec![HostMcpImportDecision {
                    source_name: "fixture".into(),
                    action: HostMcpImportAction::Import,
                }]
            )
            .await
            .is_err()
    );
    assert!(runtime.host_mcp_servers().await.unwrap().is_empty());
    assert!(!data.join("mcp.json").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
