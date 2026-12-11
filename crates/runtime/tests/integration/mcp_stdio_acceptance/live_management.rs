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
async fn saved_unreachable_server_can_be_repaired_without_reopening() {
    let root = private_test_root();
    let data = root.path().join("data");
    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let missing = root.path().join("missing-program");
    runtime
        .save_host_mcp_server(
            None,
            "fixture".into(),
            stdio_edit(root.path(), missing.to_str().unwrap()),
            None,
        )
        .await
        .unwrap();
    let rows = runtime.host_mcp_servers().await.unwrap();
    let [broken] = rows.as_slice() else {
        panic!("expected saved server")
    };
    assert_eq!(broken.status, HostMcpRecordedStatus::Skipped);
    let start = root.path().join("started");
    let exit = root.path().join("exited");
    let mut edit = stdio_edit(root.path(), FIXTURE_PYTHON);
    edit.args = McpFieldChange::Replace(vec![
        fixture().to_string_lossy().into_owned(),
        "stdio".into(),
    ]);
    edit.env = McpFieldChange::Replace(
        [
            (
                "MCP_START_MARKER".into(),
                start.to_string_lossy().into_owned(),
            ),
            (
                "MCP_EXIT_MARKER".into(),
                exit.to_string_lossy().into_owned(),
            ),
        ]
        .into(),
    );
    runtime
        .save_host_mcp_server(
            Some("fixture".into()),
            "fixture".into(),
            edit,
            Some(broken.revision.clone()),
        )
        .await
        .unwrap();
    let rows = runtime.host_mcp_servers().await.unwrap();
    let [current] = rows.as_slice() else {
        panic!("expected repaired server")
    };
    assert_eq!(current.status, HostMcpRecordedStatus::ToolsListed);
    assert_eq!(call_log_lines(&start), 1);
    assert!(matches!(
        runtime
            .remove_host_mcp_server("fixture".into(), broken.revision.clone())
            .await,
        Err(RuntimeError::McpRegistryChanged)
    ));
    assert!(!exit.exists());
    runtime
        .remove_host_mcp_server("fixture".into(), current.revision.clone())
        .await
        .unwrap();
    assert!(exit.exists());
    assert!(runtime.host_mcp_servers().await.unwrap().is_empty());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn rename_conflict_keeps_both_host_entries_unchanged() {
    let root = private_test_root();
    let data = root.path().join("data");
    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    for name in ["one", "two"] {
        let mut edit = stdio_edit(root.path(), "unused");
        edit.enabled = false;
        runtime
            .save_host_mcp_server(None, name.into(), edit, None)
            .await
            .unwrap();
    }
    let before = fs::read(data.join("mcp.json")).unwrap();
    let rows = runtime.host_mcp_servers().await.unwrap();
    let first = rows.iter().find(|row| row.name == "one").unwrap();
    let mut edit = stdio_edit(root.path(), "unused");
    edit.enabled = false;
    assert!(matches!(
        runtime
            .save_host_mcp_server(
                Some("one".into()),
                "two".into(),
                edit,
                Some(first.revision.clone())
            )
            .await,
        Err(RuntimeError::McpRegistryChanged)
    ));
    assert_eq!(fs::read(data.join("mcp.json")).unwrap(), before);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn dropping_save_observer_does_not_abandon_registered_child() {
    use tokio::io::AsyncWriteExt as _;
    let root = private_test_root();
    let data = root.path().join("data");
    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let gate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let exit = root.path().join("exited");
    let mut edit = stdio_edit(root.path(), FIXTURE_PYTHON);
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

#[tokio::test]
async fn a_server_that_never_answers_does_not_block_saving_it() {
    let root = private_test_root();
    let data = root.path().join("data");
    let runtime = open_project_free_host_runtime(&data, shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let mut edit = stdio_edit(root.path(), "sleep");
    edit.args = McpFieldChange::Replace(vec!["600".into()]);
    tokio::time::timeout(
        Duration::from_secs(45),
        runtime.save_host_mcp_server(None, "silent".into(), edit, None),
    )
    .await
    .expect("saving a silent server waited for it forever")
    .unwrap();
    let rows = runtime.host_mcp_servers().await.unwrap();
    let [silent] = rows.as_slice() else {
        panic!("expected saved server")
    };
    assert_eq!(silent.status, HostMcpRecordedStatus::Skipped);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn startup_with_saved_servers_that_never_answer_does_not_wait_for_them() {
    let root = private_test_root();
    fs::write(
        root.path().join("mcp.json"),
        serde_json::json!({"mcpServers": {"silent": {
            "command": "sleep", "args": ["600"], "cwd": root.path(),
        }, "also_silent": {
            "command": "sleep", "args": ["600"], "cwd": root.path(),
        }}})
        .to_string(),
    )
    .unwrap();
    let runtime = tokio::time::timeout(
        Duration::from_secs(30),
        open_project_free_host_runtime(root.path(), shell_environment(root.path()).await),
    )
    .await
    .expect("startup waited for a silent MCP server")
    .unwrap()
    .runtime;
    let rows = runtime.host_mcp_servers().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.status == HostMcpRecordedStatus::NotObserved)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_passing_test_brings_a_failed_server_live() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = private_test_root();
    let script = root.path().join("server.sh");
    fs::write(
        root.path().join("mcp.json"),
        serde_json::json!({"mcpServers": {"late": {
            "command": script, "cwd": root.path(),
            "env": {"MCP_CALL_LOG": root.path().join("calls")},
        }}})
        .to_string(),
    )
    .unwrap();
    let runtime = open_project_free_host_runtime(root.path(), shell_environment(root.path()).await)
        .await
        .unwrap()
        .runtime;
    let rows = runtime.host_mcp_servers().await.unwrap();
    assert_eq!(rows[0].status, HostMcpRecordedStatus::NotObserved);
    fs::write(
        &script,
        format!("#!/bin/sh\nexec python3 '{}' stdio\n", fixture().display()),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(
        runtime.test_host_mcp_server("late".into()).await.unwrap(),
        hull_runtime::HostMcpTestResult::Connected(_)
    ));
    let rows = runtime.host_mcp_servers().await.unwrap();
    assert_eq!(rows[0].status, HostMcpRecordedStatus::ToolsListed);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
