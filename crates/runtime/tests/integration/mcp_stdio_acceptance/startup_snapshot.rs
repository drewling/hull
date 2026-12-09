use super::*;
use hull_runtime::{
    HostMcpImportAction, HostMcpImportClassification, HostMcpImportDecision, HostMcpRecordedStatus,
    HostMcpTransport, open_project_free_host_runtime,
};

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
        "selected": {"command":FIXTURE_PYTHON, "args":[fixture(), "stdio"], "env":{"MCP_START_MARKER":start}},
        "unselected": {"command":FIXTURE_PYTHON, "args":[fixture(), "stdio"], "env":{"MCP_START_MARKER":start}},
        "invalid": 42,
        "invalid_type": {"type":42, "command":FIXTURE_PYTHON},
        "null_type": {"type":null, "command":FIXTURE_PYTHON, "cwd":project_root}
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
