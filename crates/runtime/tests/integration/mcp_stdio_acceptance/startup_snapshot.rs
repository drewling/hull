use super::*;
use hull_runtime::open_project_free_host_runtime;

#[tokio::test]
async fn project_configuration_is_never_started_or_imported() {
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
        .create_project(project, "Project config".into(), project_root)
        .await
        .unwrap();
    runtime
        .register_host_project_context(&data, project)
        .await
        .unwrap();
    assert!(runtime.host_mcp_servers().await.unwrap().is_empty());
    assert!(!start.exists());
    assert_eq!(fs::read(path).unwrap(), original);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
