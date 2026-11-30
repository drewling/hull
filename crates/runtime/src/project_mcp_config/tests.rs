use super::{load_host_mcp_servers, validate_host_mcp_import};
use crate::{
    McpTransportConfig, host_mcp_import, host_mcp_registry, project_root::BoundProjectRoot,
};
use serde_json::json;
use std::{collections::BTreeMap, fs, io::ErrorKind, path::Path, process::Command};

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
fn imported_stdio_keeps_the_project_root_but_registers_at_host_scope() {
    let directory = tempfile::tempdir().unwrap();
    let bound = BoundProjectRoot::open(directory.path().canonicalize().unwrap()).unwrap();
    let source = json!({
        "command": "${HULL_MCP_FIXTURE:-fixture-server}", "args": ["--stdio"],
        "env": {"FIXTURE_MODE": "test"}, "cwd": "/ignored",
    });
    let prepared = host_mcp_import::prepare_project_mcp_server(&bound, &source).unwrap();
    let (registrations, failures) =
        load_host_mcp_servers(BTreeMap::from([("fixture".into(), prepared)]));
    assert!(failures.is_empty());
    let [registration] = registrations.as_slice() else {
        panic!("expected one imported registration")
    };
    assert_eq!(registration.key.project(), None);
    let McpTransportConfig::Stdio(server) = &registration.transport else {
        panic!("expected stdio transport")
    };
    assert_eq!(server.working_directory, bound.path());
    assert_eq!(server.program, Path::new("fixture-server"));
    assert_eq!(server.arguments, ["--stdio"]);
    assert_eq!(server.environment, [("FIXTURE_MODE".into(), "test".into())]);
}

#[test]
fn host_registry_loads_valid_siblings_without_echoing_invalid_settings() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("mcp.json"), serde_json::to_vec(&json!({
        "$schema": "fixture",
        "mcpServers": {
            "remote": {"type":"http", "url":"https://mcp.example.test/tools", "headers":{"X-Fixture":"synthetic", "Authorization":"Bearer synthetic"}, "unknown":42},
            "invalid": {"type":"http", "url":"unsupported://synthetic-endpoint", "headers":{"Authorization":"Bearer synthetic-value"}},
            "disabled": {"type":"http", "url":"https://disabled.example.test/tools", "enabled":false},
        }
    })).unwrap()).unwrap();
    let registry = host_mcp_registry::read_host_mcp_registry(directory.path()).unwrap();
    let (registrations, failures) = load_host_mcp_servers(registry);
    let [registration] = registrations.as_slice() else {
        panic!("expected just the enabled valid server")
    };
    assert_eq!(registration.key.project(), None);
    assert_eq!(registration.key.server(), "remote");
    let McpTransportConfig::StreamableHttp { endpoint, .. } = &registration.transport else {
        panic!("expected HTTP transport")
    };
    assert_eq!(endpoint, "https://mcp.example.test/tools");
    let [failure] = failures.as_slice() else {
        panic!("only the invalid entry should fail")
    };
    assert_eq!(failure.server, "invalid");
    assert_eq!(failure.reason, "MCP server configuration is invalid.");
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
