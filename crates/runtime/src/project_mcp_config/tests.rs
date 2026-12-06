use super::validate_host_mcp_import;
use crate::{host_mcp_import, project_root::BoundProjectRoot};
use serde_json::json;
use std::{fs, io::ErrorKind, process::Command};

#[test]
fn import_refuses_invalid_or_oversized_json_without_changing_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(".mcp.json");
    let bound = BoundProjectRoot::open(directory.path().canonicalize().unwrap()).unwrap();
    let mut oversized = vec![b' '; crate::MAX_PROJECT_FILE_BYTES];
    oversized.extend_from_slice(b"{}");
    for bytes in [b"{".as_slice(), oversized.as_slice()] {
        fs::write(&path, bytes).unwrap();
        assert_eq!(
            host_mcp_import::read_project_mcp_import(&bound)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[cfg(unix)]
#[test]
fn import_does_not_follow_config_symlinks() {
    let directory = tempfile::tempdir().unwrap();
    let outside = directory.path().join("outside");
    let project = directory.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(&outside, b"{}").unwrap();
    std::os::unix::fs::symlink(&outside, project.join(".mcp.json")).unwrap();
    let bound = BoundProjectRoot::open(project.canonicalize().unwrap()).unwrap();
    assert!(host_mcp_import::read_project_mcp_import(&bound).is_err());
    assert_eq!(fs::read(outside).unwrap(), b"{}");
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
