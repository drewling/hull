use super::*;
use crate::{ShutdownMode, open_project_free_host_runtime};

#[tokio::test]
async fn managed_registry_changes_survive_reopening_a_private_windows_profile() {
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("profile");
    let (shell, values) = crate::startup_shell_inputs();
    let shell_environment = crate::capture_login_shell_environment(
        &shell.expect("Windows PowerShell is available"),
        values,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
    .unwrap();
    let runtime = open_project_free_host_runtime(&data, shell_environment.clone())
        .await
        .unwrap()
        .runtime;
    let name = "windows-fixture";
    let edit = HostMcpEdit {
        transport: HostMcpTransport::Stdio,
        command: McpFieldChange::Replace(data.join("unused.exe").to_string_lossy().into_owned()),
        args: McpFieldChange::Preserve,
        cwd: McpFieldChange::Replace(data.to_string_lossy().into_owned()),
        endpoint: McpFieldChange::Preserve,
        env: McpFieldChange::Replace(BTreeMap::from([(
            "SYNTHETIC_TEST_VALUE".into(),
            "local-fixture-only".into(),
        )])),
        headers: McpFieldChange::Preserve,
        client_id: McpFieldChange::Preserve,
        client_secret: McpFieldChange::Preserve,
        enabled: false,
    };
    runtime
        .save_host_mcp_server(None, name.to_owned(), edit, None)
        .await
        .unwrap();
    let before = runtime
        .host_mcp_servers()
        .await
        .unwrap()
        .into_iter()
        .find(|server| server.name == name)
        .unwrap();
    assert!(!before.enabled);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = open_project_free_host_runtime(&data, shell_environment)
        .await
        .unwrap()
        .runtime;
    let current = reopened
        .host_mcp_servers()
        .await
        .unwrap()
        .into_iter()
        .find(|server| server.name == name)
        .unwrap();
    assert_eq!(before.revision, current.revision);
    assert!(matches!(
        reopened
            .remove_host_mcp_server(name.to_owned(), "stale".into())
            .await,
        Err(RuntimeError::McpRegistryChanged)
    ));
    reopened
        .remove_host_mcp_server(name.to_owned(), current.revision)
        .await
        .unwrap();
    assert!(
        reopened
            .host_mcp_servers()
            .await
            .unwrap()
            .iter()
            .all(|server| server.name != name)
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
