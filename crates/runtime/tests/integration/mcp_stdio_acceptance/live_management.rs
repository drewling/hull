use super::*;
use hull_runtime::{
    HostMcpEdit, HostMcpRecordedStatus, HostMcpTransport, McpFieldChange,
    open_project_free_host_runtime,
};

fn stdio_edit(cwd: &Path, program: &str) -> HostMcpEdit {
    HostMcpEdit {
        transport: HostMcpTransport::Stdio,
        command: McpFieldChange::Replace(program.into()),
        args: McpFieldChange::Preserve,
        cwd: McpFieldChange::Replace(cwd.to_string_lossy().into_owned()),
        endpoint: McpFieldChange::Preserve,
        env: McpFieldChange::Preserve,
        headers: McpFieldChange::Preserve,
        enabled: true,
    }
}

#[tokio::test]
async fn dropping_save_observer_does_not_abandon_registered_child() {
    use tokio::io::AsyncWriteExt as _;
    let root = tempfile::tempdir().unwrap();
    let runtime = open_project_free_host_runtime(root.path(), shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit = root.path().join("exited");
    let mut edit = stdio_edit(root.path(), "python3");
    edit.args = McpFieldChange::Replace(vec![
        fixture().to_string_lossy().into_owned(),
        "stdio".into(),
    ]);
    edit.env = McpFieldChange::Replace(
        [
            (
                "MCP_REQUEST_GATE".into(),
                gate.local_addr().unwrap().to_string(),
            ),
            (
                "MCP_EXIT_MARKER".into(),
                exit.to_string_lossy().into_owned(),
            ),
        ]
        .into(),
    );
    let saving = runtime.clone();
    let observer = tokio::spawn(async move {
        saving
            .save_host_mcp_server(None, "fixture".into(), edit, None)
            .await
    });
    let (mut connection, _) = tokio::time::timeout(Duration::from_secs(10), gate.accept())
        .await
        .unwrap()
        .unwrap();
    observer.abort();
    assert!(observer.await.unwrap_err().is_cancelled());
    connection.write_all(b"1").await.unwrap();
    let rows = tokio::time::timeout(Duration::from_secs(10), runtime.host_mcp_servers())
        .await
        .unwrap()
        .unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected committed save to survive observer")
    };
    assert_eq!(row.status, HostMcpRecordedStatus::ToolsListed);
    tokio::time::timeout(
        Duration::from_secs(10),
        runtime.shutdown(ShutdownMode::Drain),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(exit.exists());
}

/// Hull once had a built-in under this name, so `mcp.json` may still hold its switch.
#[tokio::test]
async fn a_switch_for_a_removed_builtin_is_not_listed_and_frees_its_name() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("mcp.json"),
        r#"{"mcpServers": {"browser-use": {"enabled": true}}}"#,
    )
    .unwrap();
    let runtime = open_project_free_host_runtime(root.path(), shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    assert!(runtime.host_mcp_servers().await.unwrap().is_empty());

    let mut edit = stdio_edit(root.path(), "python3");
    edit.args = McpFieldChange::Replace(vec![
        fixture().to_string_lossy().into_owned(),
        "stdio".into(),
    ]);
    runtime
        .save_host_mcp_server(None, "browser-use".into(), edit, None)
        .await
        .unwrap();
    let rows = runtime.host_mcp_servers().await.unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected the user's own server")
    };
    assert_eq!(row.name, "browser-use");
    assert_eq!(row.status, HostMcpRecordedStatus::ToolsListed);
    assert!(!row.built_in);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
