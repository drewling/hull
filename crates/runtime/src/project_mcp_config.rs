use hull_core::{ContentHash, ProjectId};
use hull_mcp::{HttpHeaders, StdioServer};
use serde::Deserialize;
use std::{collections::BTreeMap, ffi::OsString, fs, path::Path};
use thiserror::Error;

use crate::{
    McpServerFailure, McpServerRegistration, ProjectMcpStartupOutcome, ProjectMcpStartupServer,
    ProjectMcpStartupSnapshot, ProjectMcpTransportKind,
};

const PROJECT_MCP_CONFIG: &str = ".mcp.json";

/// Safe errors for loading a project's MCP server configuration.
#[derive(Debug, Error)]
pub enum HostMcpConfigError {
    #[error("could not read project MCP configuration")]
    Read(#[source] std::io::Error),
    #[error("project MCP server entry is invalid")]
    Invalid,
    #[error("project MCP configuration is invalid")]
    InvalidJson(#[source] serde_json::Error),
}

#[derive(Deserialize)]
struct ProjectMcpFile {
    #[serde(default, rename = "mcpServers")]
    servers: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct ProjectMcpServer {
    #[serde(default, rename = "type")]
    transport: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
}

/// Loaded Runtime registrations, per-entry failures, and their safe startup metadata.
pub(crate) struct LoadedProjectMcpServers {
    pub(crate) registrations: Vec<McpServerRegistration>,
    pub(crate) failures: Vec<McpServerFailure>,
    pub(crate) snapshot: ProjectMcpStartupSnapshot,
}

/// Loads every server that parses and returns named failures for entries that are skipped. Unknown keys are ignored, so configs written for other tools work.
pub(crate) fn load_project_mcp_servers(
    project: ProjectId,
    project_root: &Path,
) -> Result<(Vec<McpServerRegistration>, Vec<McpServerFailure>), HostMcpConfigError> {
    let loaded = load_project_mcp_startup_data(project, project_root)?;
    Ok((loaded.registrations, loaded.failures))
}

pub(crate) fn load_project_mcp_startup_data(
    project: ProjectId,
    project_root: &Path,
) -> Result<LoadedProjectMcpServers, HostMcpConfigError> {
    let path = project_root.join(PROJECT_MCP_CONFIG);
    let contents = match fs::read(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LoadedProjectMcpServers {
                registrations: Vec::new(),
                failures: Vec::new(),
                snapshot: ProjectMcpStartupSnapshot::default(),
            });
        }
        Err(error) => return Err(HostMcpConfigError::Read(error)),
    };
    let config: ProjectMcpFile =
        serde_json::from_slice(&contents).map_err(HostMcpConfigError::InvalidJson)?;
    let revision = ContentHash::sha256(&contents);
    let mut registrations = Vec::new();
    let mut failures = Vec::new();
    let mut snapshot = ProjectMcpStartupSnapshot::default();
    for (name, value) in config.servers {
        let entry = ProjectMcpStartupServer {
            name: (!name.trim().is_empty()).then(|| name.clone()),
            transport: project_mcp_transport_kind(&value),
            outcome: ProjectMcpStartupOutcome::Unknown,
        };
        let parsed = serde_json::from_value::<ProjectMcpServer>(value)
            .map_err(|_| HostMcpConfigError::Invalid)
            .and_then(|server| {
                parse_project_server(project, project_root, &name, &server, &revision)
            });
        match parsed {
            Ok(registration) => {
                registrations.push(registration);
                snapshot.servers.push(entry);
            }
            Err(error) => {
                failures.push(McpServerFailure {
                    server: name,
                    reason: error.to_string(),
                });
                snapshot.servers.push(ProjectMcpStartupServer {
                    outcome: ProjectMcpStartupOutcome::Skipped,
                    ..entry
                });
            }
        }
    }
    Ok(LoadedProjectMcpServers {
        registrations,
        failures,
        snapshot,
    })
}

fn project_mcp_transport_kind(value: &serde_json::Value) -> Option<ProjectMcpTransportKind> {
    let object = value.as_object()?;
    match object.get("type") {
        None => Some(ProjectMcpTransportKind::Stdio),
        Some(kind) => match kind.as_str()? {
            "stdio" => Some(ProjectMcpTransportKind::Stdio),
            "http" => Some(ProjectMcpTransportKind::StreamableHttp),
            _ => None,
        },
    }
}

fn parse_project_server(
    project: ProjectId,
    project_root: &Path,
    name: &str,
    server: &ProjectMcpServer,
    revision: &ContentHash,
) -> Result<McpServerRegistration, HostMcpConfigError> {
    if name.trim().is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    match server.transport.as_deref().unwrap_or("stdio") {
        "stdio" => parse_stdio_server(project, project_root, name, server, revision.clone()),
        "http" => parse_http_server(project, name, server, revision.clone()),
        _ => Err(HostMcpConfigError::Invalid),
    }
}

fn parse_stdio_server(
    project: ProjectId,
    project_root: &Path,
    name: &str,
    server: &ProjectMcpServer,
    revision: ContentHash,
) -> Result<McpServerRegistration, HostMcpConfigError> {
    if server.url.is_some() || !server.headers.is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let command = server
        .command
        .as_deref()
        .ok_or(HostMcpConfigError::Invalid)
        .and_then(expand_mcp_value)?;
    if command.trim().is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let arguments = server
        .args
        .iter()
        .map(|value| expand_mcp_value(value).map(OsString::from))
        .collect::<Result<Vec<_>, _>>()?;
    let environment = server
        .env
        .iter()
        .map(|(key, value)| {
            if key.is_empty() || key.contains('=') || key.contains('\0') {
                return Err(HostMcpConfigError::Invalid);
            }
            expand_mcp_value(value).map(|value| (OsString::from(key), OsString::from(value)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let config = StdioServer {
        program: command.into(),
        arguments,
        working_directory: project_root.to_path_buf(),
        environment,
    };
    Ok(McpServerRegistration::stdio(
        project, name, revision, config,
    ))
}

fn parse_http_server(
    project: ProjectId,
    name: &str,
    server: &ProjectMcpServer,
    revision: ContentHash,
) -> Result<McpServerRegistration, HostMcpConfigError> {
    if server.command.is_some() || !server.args.is_empty() || !server.env.is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let endpoint = server
        .url
        .as_deref()
        .ok_or(HostMcpConfigError::Invalid)
        .and_then(expand_mcp_value)?;
    if !crate::host_config::valid_endpoint(&endpoint) {
        return Err(HostMcpConfigError::Invalid);
    }
    let headers = server
        .headers
        .iter()
        .map(|(name, value)| expand_mcp_value(value).map(|value| (name.clone(), value)))
        .collect::<Result<Vec<_>, _>>()?;
    let headers = HttpHeaders::new(headers).map_err(|_| HostMcpConfigError::Invalid)?;
    Ok(McpServerRegistration::streamable_http(
        project, name, revision, endpoint, headers,
    ))
}

fn expand_mcp_value(value: &str) -> Result<String, HostMcpConfigError> {
    let mut expanded = String::with_capacity(value.len());
    let mut remaining = value;
    while let Some(start) = remaining.find("${") {
        expanded.push_str(&remaining[..start]);
        let expression = &remaining[start + 2..];
        let Some(end) = expression.find('}') else {
            return Err(HostMcpConfigError::Invalid);
        };
        let tail = &expression[end + 1..];
        let expression = &expression[..end];
        let (name, default) = expression
            .split_once(":-")
            .map_or((expression, None), |(name, default)| (name, Some(default)));
        if name.is_empty()
            || !name
                .chars()
                .all(|character| character == '_' || character.is_ascii_alphanumeric())
        {
            return Err(HostMcpConfigError::Invalid);
        }
        match default {
            Some(default) => expanded.push_str(default),
            None => return Err(HostMcpConfigError::Invalid),
        }
        remaining = tail;
    }
    expanded.push_str(remaining);
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::{load_project_mcp_servers, load_project_mcp_startup_data};
    use hull_core::ProjectId;
    use std::{fs, process::Command};

    #[test]
    fn missing_project_mcp_config_is_an_empty_registration_set() {
        let directory = tempfile::tempdir().unwrap();
        let servers = load_project_mcp_servers(ProjectId::new(), directory.path())
            .unwrap()
            .0;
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

        let servers = load_project_mcp_servers(project, directory.path())
            .unwrap()
            .0;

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

        let servers = load_project_mcp_servers(project, directory.path())
            .unwrap()
            .0;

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

        let Err(error) = load_project_mcp_servers(ProjectId::new(), directory.path()) else {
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

        let servers = load_project_mcp_servers(ProjectId::new(), directory.path())
            .unwrap()
            .0;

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

        let servers = load_project_mcp_servers(ProjectId::new(), directory.path())
            .unwrap()
            .0;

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
            let servers = load_project_mcp_servers(ProjectId::new(), directory.path())
                .unwrap()
                .0;
            assert!(
                servers.is_empty(),
                "host environment variables must not be expanded from project config"
            );
        }
    }
}
