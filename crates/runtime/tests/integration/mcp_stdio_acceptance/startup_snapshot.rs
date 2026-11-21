use super::*;
use hull_runtime::{ProjectMcpStartupOutcome as Outcome, ProjectMcpTransportKind::Stdio};

fn write_snapshot_config(root: &Path, project_root: &Path) {
    let config = serde_json::json!({
        "mcpServers": {
            "broken": {
                "command": root.join("missing-mcp").to_string_lossy(),
                "args": ["private-argument"],
                "env": {"PRIVATE_TOKEN": "private-value"}
            },
            "invalid": 42,
            "unsupported": {
                "type": "sse",
                "url": "https://mcp.example/private",
                "headers": {"Authorization": "Bearer private-header"}
            },
            "": {"command": ""},
            "healthy": {"command": "python3", "args": [fixture().to_string_lossy(), "stdio"]}
        }
    });
    fs::write(
        project_root.join(".mcp.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
}

fn assert_snapshot_hides_config_values(snapshot: &hull_runtime::ProjectMcpStartupSnapshot) {
    let debug = format!("{snapshot:?}");
    for value in [
        "private-argument",
        "private-value",
        "mcp.example",
        "private-header",
        "sse",
    ] {
        assert!(!debug.contains(value));
    }
}

fn make_runtime(
    data_dir: &Path,
    shell_environment: Option<hull_runtime::ShellEnvironment>,
) -> Runtime {
    fs::create_dir_all(data_dir).unwrap();
    Runtime::new_with_tools(
        Store::open(data_dir.join("hull.sqlite")).unwrap(),
        data_dir.join("artifacts"),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        shell_environment,
    )
    .unwrap()
}

fn assert_entry(
    snapshot: &hull_runtime::ProjectMcpStartupSnapshot,
    name: Option<&str>,
    transport: Option<hull_runtime::ProjectMcpTransportKind>,
    outcome: hull_runtime::ProjectMcpStartupOutcome,
) {
    let entry = snapshot
        .servers
        .iter()
        .find(|entry| entry.name.as_deref() == name)
        .unwrap();
    assert_eq!(entry.transport, transport);
    assert_eq!(entry.outcome, outcome);
}

#[tokio::test]
async fn project_snapshot_reports_safe_scoped_startup_outcomes() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("data");
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    write_snapshot_config(root.path(), &project_root);
    let project = ProjectId::new();
    let runtime = make_runtime(&data_dir, Some(shell_environment(root.path()).await));
    runtime
        .create_project(project, "MCP snapshot".into(), project_root)
        .await
        .unwrap();
    let other_project = ProjectId::new();
    assert!(
        runtime
            .project_mcp_startup_snapshot(project)
            .unwrap()
            .is_none()
    );
    runtime
        .register_host_project_context(&data_dir, project)
        .await
        .unwrap();
    assert!(
        runtime
            .project_mcp_startup_snapshot(other_project)
            .unwrap()
            .is_none()
    );
    let snapshot = runtime
        .project_mcp_startup_snapshot(project)
        .unwrap()
        .unwrap();

    assert_eq!(snapshot.servers.len(), 5);
    assert_entry(&snapshot, Some("healthy"), Some(Stdio), Outcome::Registered);
    assert_entry(&snapshot, Some("broken"), Some(Stdio), Outcome::Skipped);
    assert_entry(&snapshot, Some("invalid"), None, Outcome::Skipped);
    assert_entry(&snapshot, Some("unsupported"), None, Outcome::Skipped);
    assert_entry(&snapshot, None, Some(Stdio), Outcome::Skipped);
    assert_snapshot_hides_config_values(&snapshot);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn project_snapshot_distinguishes_empty_unobserved_and_parse_failure() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("data");
    let empty_root = root.path().join("empty");
    let invalid_root = root.path().join("invalid");
    fs::create_dir_all(&data_dir).unwrap();
    fs::create_dir_all(&empty_root).unwrap();
    fs::create_dir_all(&invalid_root).unwrap();
    fs::write(invalid_root.join(".mcp.json"), "{").unwrap();
    let runtime = make_runtime(&data_dir, None);
    let empty_project = ProjectId::new();
    let invalid_project = ProjectId::new();
    runtime
        .create_project(empty_project, "Empty MCP".into(), empty_root)
        .await
        .unwrap();
    runtime
        .create_project(invalid_project, "Invalid MCP".into(), invalid_root)
        .await
        .unwrap();
    assert!(
        runtime
            .project_mcp_startup_snapshot(empty_project)
            .unwrap()
            .is_none()
    );
    runtime
        .register_host_project_context(&data_dir, empty_project)
        .await
        .unwrap();
    let empty = runtime
        .project_mcp_startup_snapshot(empty_project)
        .unwrap()
        .unwrap();
    assert!(empty.servers.is_empty());
    assert!(
        runtime
            .register_host_project_context(&data_dir, invalid_project)
            .await
            .is_err()
    );
    assert!(
        runtime
            .project_mcp_startup_snapshot(invalid_project)
            .unwrap()
            .is_none()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
