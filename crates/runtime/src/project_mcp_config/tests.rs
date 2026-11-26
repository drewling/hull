use super::load_project_mcp_startup_data;
use hull_core::ProjectId;
use std::{fs, process::Command};

#[test]
fn updates_refuse_invalid_json_without_changing_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(".mcp.json");
    fs::write(&path, b"{").unwrap();
    let bound =
        crate::project_root::BoundProjectRoot::open(fs::canonicalize(directory.path()).unwrap())
            .unwrap();
    let result = super::update_project_mcp_file(
        &bound,
        ProjectId::new(),
        "new",
        Some(serde_json::json!({"command":"server"})),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(path).unwrap(), b"{");
}

#[cfg(unix)]
#[test]
fn updates_do_not_follow_config_symlinks() {
    let directory = tempfile::tempdir().unwrap();
    let outside = directory.path().join("outside");
    let project = directory.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(&outside, b"{}").unwrap();
    std::os::unix::fs::symlink(&outside, project.join(".mcp.json")).unwrap();
    let bound =
        crate::project_root::BoundProjectRoot::open(fs::canonicalize(project).unwrap()).unwrap();
    let result = super::update_project_mcp_file(
        &bound,
        ProjectId::new(),
        "new",
        Some(serde_json::json!({"command":"server"})),
    );
    assert!(result.is_err());
    assert_eq!(fs::read(outside).unwrap(), b"{}");
}

#[test]
fn missing_project_mcp_config_is_an_empty_registration_set() {
    let directory = tempfile::tempdir().unwrap();
    let servers = load_project_mcp_startup_data(ProjectId::new(), directory.path())
        .unwrap()
        .registrations;
    assert!(servers.is_empty());
}

#[test]
fn loads_project_stdio_mcp_servers_with_project_scope_and_root() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join(".mcp.json"),
        r#"{"mcpServers":{"fixture":{"type":"stdio","command":"${HULL_MCP_TEST_UNSET_6F71:-fixture-server}","args":["--stdio"],"env":{"FIXTURE_MODE":"test"}}}}"#,
    )
    .unwrap();
    let project = ProjectId::new();

    let servers = load_project_mcp_startup_data(project, directory.path())
        .unwrap()
        .registrations;

    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].key.project(), project);
    match &servers[0].transport {
        crate::McpTransportConfig::Stdio(server) => {
            assert_eq!(
                fs::canonicalize(&server.working_directory).unwrap(),
                fs::canonicalize(directory.path()).unwrap()
            );
            assert_eq!(server.program, std::path::Path::new("fixture-server"));
            assert_eq!(server.arguments, ["--stdio"]);
            assert_eq!(server.environment, [("FIXTURE_MODE".into(), "test".into())]);
        }
        crate::McpTransportConfig::StreamableHttp { .. } => {
            panic!("stdio config should register a stdio transport");
        }
    }
}

#[test]
fn loads_project_streamable_http_mcp_server_with_bearer_auth() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join(".mcp.json"),
        r#"{"mcpServers":{"fixture":{"type":"http","url":"https://mcp.example/tools","headers":{"authorization":"Bearer ${HULL_MCP_TEST_TOKEN_6F71:-fixture-token}"}}}}"#,
    )
    .unwrap();
    let project = ProjectId::new();

    let servers = load_project_mcp_startup_data(project, directory.path())
        .unwrap()
        .registrations;

    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].key.project(), project);
    match &servers[0].transport {
        crate::McpTransportConfig::StreamableHttp { endpoint, .. } => {
            assert_eq!(endpoint, "https://mcp.example/tools");
        }
        crate::McpTransportConfig::Stdio(_) => {
            panic!("HTTP config should register a Streamable HTTP transport");
        }
    }
}

#[test]
fn startup_snapshot_keeps_http_transport_without_endpoint_or_headers() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join(".mcp.json"),
        r#"{"mcpServers":{"remote":{"type":"http","url":"https://mcp.example/private","headers":{"Authorization":"Bearer snapshot-secret"}}}}"#,
    )
    .unwrap();

    let loaded = load_project_mcp_startup_data(ProjectId::new(), directory.path()).unwrap();
    let entry = &loaded.snapshot.servers[0];

    assert_eq!(entry.name.as_deref(), Some("remote"));
    assert_eq!(
        entry.transport,
        Some(super::super::ProjectMcpTransportKind::StreamableHttp)
    );
    assert_eq!(
        entry.outcome,
        super::super::ProjectMcpStartupOutcome::Unknown
    );
    let debug = format!("{:?}", loaded.snapshot);
    assert!(!debug.contains("mcp.example"));
    assert!(!debug.contains("snapshot-secret"));
}

#[test]
fn invalid_json_preserves_parse_cause_and_public_message() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join(".mcp.json"), b"{").unwrap();

    let Err(error) = load_project_mcp_startup_data(ProjectId::new(), directory.path()) else {
        panic!("invalid JSON should be rejected");
    };

    assert_eq!(error.to_string(), "project MCP configuration is invalid");
    assert!(
        std::error::Error::source(&error)
            .and_then(|source| source.downcast_ref::<serde_json::Error>())
            .is_some()
    );
}

#[test]
fn a_bad_server_entry_fails_alone_and_the_rest_load() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join(".mcp.json"),
        r#"{"mcpServers":{
            "empty-command":{"command":"","env":{"TOKEN":"secret"}},
            "not-an-object":42,
            "events":{"type":"sse","url":"https://mcp.example/sse"},
            "good":{"command":"fixture-server"}
        }}"#,
    )
    .unwrap();

    let servers = load_project_mcp_startup_data(ProjectId::new(), directory.path())
        .unwrap()
        .registrations;

    assert_eq!(servers.len(), 1);
}

#[test]
fn unknown_keys_and_arbitrary_headers_are_accepted() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(
        directory.path().join(".mcp.json"),
        r#"{"$schema":"x","mcpServers":{
            "local":{"command":"fixture-server","timeout":30},
            "remote":{"type":"http","url":"https://mcp.example/tools","headers":{"X-Api-Key":"k","Authorization":"Bearer t"}}
        }}"#,
    )
    .unwrap();

    let servers = load_project_mcp_startup_data(ProjectId::new(), directory.path())
        .unwrap()
        .registrations;

    assert_eq!(servers.len(), 2);
}

#[test]
fn rejects_host_secret_expansion_in_mcp_url_bearer_and_stdio_environment() {
    let test_binary = std::env::current_exe().unwrap();
    let output = Command::new(test_binary)
        .arg("--exact")
        .arg("project_mcp_config::tests::host_secret_expansion_child")
        .env("OPENAI_API_KEY", "fixture-host-secret")
        .env("HULL_MCP_SECRET_TEST_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "child test failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn host_secret_expansion_child() {
    if std::env::var_os("HULL_MCP_SECRET_TEST_CHILD").is_none() {
        return;
    }
    assert_eq!(
        std::env::var("OPENAI_API_KEY").as_deref(),
        Ok("fixture-host-secret")
    );

    let http_directory = tempfile::tempdir().unwrap();
    fs::write(
        http_directory.path().join(".mcp.json"),
        r#"{"mcpServers":{"fixture":{"type":"http","url":"https://mcp.example/${OPENAI_API_KEY}"}}}"#,
    )
    .unwrap();
    let bearer_directory = tempfile::tempdir().unwrap();
    fs::write(
        bearer_directory.path().join(".mcp.json"),
        r#"{"mcpServers":{"fixture":{"type":"http","url":"https://mcp.example/tools","headers":{"authorization":"Bearer ${OPENAI_API_KEY}"}}}}"#,
    )
    .unwrap();
    let stdio_directory = tempfile::tempdir().unwrap();
    fs::write(
        stdio_directory.path().join(".mcp.json"),
        r#"{"mcpServers":{"fixture":{"type":"stdio","command":"fixture-server","env":{"TOKEN":"${OPENAI_API_KEY}"}}}}"#,
    )
    .unwrap();

    for directory in [http_directory, bearer_directory, stdio_directory] {
        let servers = load_project_mcp_startup_data(ProjectId::new(), directory.path())
            .unwrap()
            .registrations;
        assert!(
            servers.is_empty(),
            "host environment variables must not be expanded from project config"
        );
    }
}
