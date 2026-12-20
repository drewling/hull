use super::validate_host_mcp_import;
use serde_json::json;
use std::process::Command;

#[cfg(target_os = "macos")]
#[test]
fn cua_setup_only_accepts_the_enabled_bundled_driver() {
    let driver = std::path::Path::new("/Applications/Hull.app/Contents/MacOS/cua-driver");
    assert!(super::is_enabled_cua_driver(
        &json!({ "command": driver, "enabled": true }),
        driver
    ));
    assert!(!super::is_enabled_cua_driver(
        &json!({ "command": "/usr/local/bin/computer-use", "enabled": true }),
        driver
    ));
    assert!(!super::is_enabled_cua_driver(
        &json!({ "command": driver, "enabled": false }),
        driver
    ));
}

#[test]
fn host_mcp_never_expands_a_process_environment_value() {
    // Set a synthetic value in the child without mutating the concurrent test process.
    let output = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("project_mcp_config::tests::host_secret_expansion_child")
        .env("HULL_MCP_TEST_SECRET", "fixture-host-secret")
        .env("HULL_MCP_SECRET_TEST_CHILD", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "secret expansion child failed");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}

#[test]
fn host_secret_expansion_child() {
    if std::env::var_os("HULL_MCP_SECRET_TEST_CHILD").is_none() {
        return;
    }
    assert_eq!(
        std::env::var("HULL_MCP_TEST_SECRET").as_deref(),
        Ok("fixture-host-secret")
    );
    let directory = tempfile::tempdir().unwrap();
    let fixtures = [
        json!({"type":"http", "url":"https://mcp.example.test/${HULL_MCP_TEST_SECRET}"}),
        json!({"type":"http", "url":"https://mcp.example.test/tools", "headers":{"Authorization":"Bearer ${HULL_MCP_TEST_SECRET}"}}),
        json!({"command":"fixture-server", "cwd":directory.path(), "env":{"TOKEN":"${HULL_MCP_TEST_SECRET}"}}),
    ];
    for fixture in fixtures {
        assert!(!validate_host_mcp_import("fixture", &fixture));
    }
}
