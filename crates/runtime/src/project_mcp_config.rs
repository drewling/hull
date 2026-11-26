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

pub(crate) async fn manage(
    runtime: &crate::Runtime,
    context: &crate::ToolExecutionContext,
    call: &hull_core::ToolCall,
    cancellation: tokio_util::sync::CancellationToken,
) -> hull_core::ToolOutcome {
    let target = call
        .arguments()
        .get("project_id")
        .and_then(|value| serde_json::from_value::<ProjectId>(value.clone()).ok())
        .or_else(|| context.run.project());
    let Some(project) = target else {
        return crate::tools::tool_error("project_required", "Select a project.");
    };
    let Some(name) = call
        .arguments()
        .get("name")
        .and_then(serde_json::Value::as_str)
    else {
        return crate::tools::tool_error("invalid_tool_arguments", "A server name is required.");
    };
    let server = call.arguments().get("server").cloned();
    if cancellation.is_cancelled() {
        return hull_core::ToolOutcome::Cancelled;
    }
    match runtime
        .manage_project_mcp(project, name.to_owned(), server, &cancellation)
        .await
    {
        Ok(()) => crate::tools::tool_success("MCP configuration updated.".into()),
        Err(message) => crate::tools::tool_error("mcp_config", message),
    }
}

pub(crate) fn update_project_mcp_file(
    bound: &crate::project_root::BoundProjectRoot,
    project: ProjectId,
    name: &str,
    server: Option<serde_json::Value>,
) -> Result<Option<McpServerRegistration>, &'static str> {
    use std::{
        io::{Cursor, Read},
        os::fd::{AsRawFd, FromRawFd},
    };
    if name.trim().is_empty() {
        return Err("Server name cannot be empty.");
    }
    bound
        .verify_current()
        .map_err(|_| "Project folder changed or is unavailable.")?;
    let path = hull_core::ProjectRelativePath::new(PROJECT_MCP_CONFIG.to_owned())
        .map_err(|_| "MCP configuration path is invalid.")?;
    let (parent, leaf) = bound
        .open_parent(&path, false)
        .map_err(|_| "MCP configuration cannot be opened safely.")?;
    // SAFETY: parent is an open directory and leaf is a NUL-terminated relative name.
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    let (mut config, expected) = if descriptor < 0 {
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::NotFound {
            return Err("MCP configuration cannot be opened safely.");
        }
        (serde_json::json!({}), None)
    } else {
        // SAFETY: openat returned a fresh descriptor owned by this File.
        let file = unsafe { std::fs::File::from_raw_fd(descriptor) };
        if !file
            .metadata()
            .map_err(|_| "MCP configuration cannot be read.")?
            .is_file()
        {
            return Err("MCP configuration is not a regular file.");
        }
        let mut bytes = Vec::new();
        file.take(crate::MAX_PROJECT_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "MCP configuration cannot be read.")?;
        if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
            return Err("MCP configuration is too large.");
        }
        let value = serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|_| "MCP configuration is invalid JSON; it was not changed.")?;
        (value, Some(ContentHash::sha256(&bytes)))
    };
    let root = config
        .as_object_mut()
        .ok_or("MCP configuration must be an object.")?;
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("mcpServers must be an object.")?;
    if let Some(value) = &server {
        if servers.contains_key(name) {
            return Err("An MCP server with that name already exists.");
        }
        servers.insert(name.to_owned(), value.clone());
    } else if servers.remove(name).is_none() {
        return Err("No MCP server with that name exists.");
    }
    let bytes = serde_json::to_vec_pretty(&config)
        .map_err(|_| "MCP configuration cannot be serialized.")?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err("MCP configuration is too large.");
    }
    let registration = server
        .map(|value| {
            let parsed = serde_json::from_value::<ProjectMcpServer>(value)
                .map_err(|_| "MCP server configuration is invalid.")?;
            parse_project_server(
                project,
                bound.path(),
                name,
                &parsed,
                &ContentHash::sha256(&bytes),
            )
            .map_err(|_| "MCP server configuration is invalid.")
        })
        .transpose()?;
    bound
        .verify_current()
        .map_err(|_| "Project folder changed or is unavailable.")?;
    crate::project_file_write::replace_in_directory(
        &parent,
        &leaf,
        expected.as_ref(),
        Some(Cursor::new(bytes)),
    )
    .map_err(|_| "MCP configuration changed or could not be saved.")?;
    bound
        .verify_current()
        .map_err(|_| "Project folder changed while saving MCP configuration.")?;
    Ok(registration)
}

#[cfg(test)]
mod tests;
