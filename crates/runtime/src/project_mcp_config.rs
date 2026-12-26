use hull_core::ContentHash;
use hull_mcp::{HttpHeaders, StdioServer};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};
use thiserror::Error;

use crate::{HostMcpTransport, McpServerFailure, McpServerRegistration, ShellEnvironment};

/// Login-shell variables `${VAR}` reads; never Hull's own process environment.
type Variables = [(OsString, OsString)];

/// Safe errors for loading MCP server configuration.
#[derive(Debug, Error)]
pub enum HostMcpConfigError {
    #[error("could not read MCP configuration")]
    Read(#[source] std::io::Error),
    #[error("MCP server entry is invalid")]
    Invalid,
    #[error("MCP configuration is invalid")]
    InvalidJson(#[source] serde_json::Error),
    #[error("MCP server transport is not supported")]
    Unsupported(&'static str),
    #[error("MCP server uses the unset variable {0}")]
    Unset(String),
}

impl HostMcpConfigError {
    /// Why the server is not used, in words for the user. Never carries a configured value.
    pub(crate) fn reason(&self) -> String {
        match self {
            Self::Unsupported(reason) => (*reason).into(),
            Self::Unset(name) => {
                format!("It uses ${{{name}}}, which your shell environment does not set.")
            }
            _ => "Its settings in mcp.json are invalid.".into(),
        }
    }
}

/// How an entry connects, read as Claude Code and Codex do: `streamable-http` is HTTP, and an
/// entry with a `url` and no `type` or `command` is remote.
pub(crate) fn transport(server: &serde_json::Value) -> HostMcpTransport {
    match server.get("type") {
        Some(value) => match value.as_str() {
            Some("stdio") => HostMcpTransport::Stdio,
            Some("http" | "streamable-http") => HostMcpTransport::Http,
            _ => HostMcpTransport::Unknown,
        },
        None if server.get("url").is_some() && server.get("command").is_none() => {
            HostMcpTransport::Http
        }
        None if server.is_object() => HostMcpTransport::Stdio,
        None => HostMcpTransport::Unknown,
    }
}

#[derive(Deserialize)]
struct ProjectMcpServer {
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
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default = "default_enabled")]
    enabled: bool,
    /// Tool name patterns to offer: `name`, `prefix*`, or `!pattern` to leave out.
    #[serde(default)]
    tools: Vec<String>,
}

#[cfg(target_os = "macos")]
fn desktop_helper() -> Option<PathBuf> {
    let driver = std::env::current_exe().ok()?.with_file_name("hull-desktop");
    driver.is_file().then_some(driver)
}
#[cfg(not(target_os = "macos"))]
fn desktop_helper() -> Option<PathBuf> {
    None
}

/// Discovery is shared. Only the private worker can execute actions.
pub(crate) fn desktop_worker_config(
    key: &hull_mcp::SessionKey,
    server: &mut StdioServer,
) -> Option<StdioServer> {
    if key.project().is_some()
        || key.server() != "computer-use"
        || !server.arguments.is_empty()
        || desktop_helper().as_ref() != Some(&server.program)
    {
        return None;
    }
    let worker = server.clone();
    server.arguments.push("--catalog".into());
    Some(worker)
}

#[cfg(target_os = "macos")]
pub(crate) struct DesktopWorker {
    pub(crate) session: std::sync::Arc<hull_mcp::McpSession>,
    _on_drop: tokio_util::sync::DropGuard,
}

/// A run's private desktop worker, started on first use.
#[cfg(target_os = "macos")]
pub(crate) type DesktopWorkerSlot = tokio::sync::Mutex<Option<DesktopWorker>>;

/// The run's worker, or a new one when a timeout, lost response or crash stopped the last. The
/// call that stopped it is never sent again, and the new worker holds none of its snapshots.
#[cfg(target_os = "macos")]
pub(crate) async fn live_desktop_worker(
    slot: &DesktopWorkerSlot,
    key: &hull_mcp::SessionKey,
    server: &StdioServer,
    environment: &[(OsString, OsString)],
    stop: &tokio_util::sync::CancellationToken,
) -> std::io::Result<std::sync::Arc<hull_mcp::McpSession>> {
    let mut slot = slot.lock().await;
    if let Some(worker) = slot.as_ref()
        && !worker.session.is_lost()
    {
        return Ok(worker.session.clone());
    }
    let worker =
        start_desktop_worker(key.clone(), server.clone(), environment, stop.child_token()).await?;
    let session = worker.session.clone();
    *slot = Some(worker);
    Ok(session)
}

#[cfg(target_os = "macos")]
async fn start_desktop_worker(
    key: hull_mcp::SessionKey,
    server: StdioServer,
    environment: &[(OsString, OsString)],
    stop: tokio_util::sync::CancellationToken,
) -> std::io::Result<DesktopWorker> {
    let session = hull_mcp::McpSession::connect_stdio(key, server, environment, None, stop.clone())
        .await
        .map_err(std::io::Error::other)?;
    session
        .discover_tools()
        .await
        .map_err(std::io::Error::other)?;
    let session = std::sync::Arc::new(session);
    let worker = session.clone();
    tokio::spawn(async move {
        worker.stopped().await;
        if let Err(error) = worker.close().await {
            tracing::warn!(%error, "Could not stop desktop worker");
        }
    });
    Ok(DesktopWorker {
        session,
        _on_drop: stop.drop_guard(),
    })
}

/// The bundled driver when `computer_use` is the enabled built-in server rather than a custom one.
#[cfg(target_os = "macos")]
fn bundled_desktop_helper(computer_use: &serde_json::Value) -> Option<PathBuf> {
    desktop_helper().filter(|driver| {
        computer_use["command"] == driver.to_string_lossy().as_ref()
            && computer_use["enabled"] != false
    })
}
/// The host MCP servers from `mcp.json`.
pub(crate) fn host_mcp_servers(
    data_dir: &Path,
    environment: Option<&ShellEnvironment>,
) -> std::io::Result<(Vec<McpServerRegistration>, Vec<McpServerFailure>)> {
    let servers =
        with_builtin_mcp_servers(crate::host_mcp_registry::read_host_mcp_registry(data_dir)?);
    Ok(load_host_mcp_servers(
        servers,
        environment.map_or(&[], ShellEnvironment::values),
    ))
}

/// Asks macOS, in Hull's name, for the Accessibility and Screen Recording access the built-in
/// computer-use server needs, only when the user enables or tests that server. It returns at once;
/// macOS shows its own prompt only while access is undecided.
#[cfg(target_os = "macos")]
pub(super) fn request_screen_access(computer_use: &serde_json::Value) {
    if bundled_desktop_helper(computer_use).is_none() {
        return;
    }
    use core_foundation::{
        base::TCFType, boolean::CFBoolean, dictionary::CFDictionary, string::CFString,
    };
    use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrustedWithOptions(
            options: core_foundation::dictionary::CFDictionaryRef,
        ) -> bool;
    }
    let prompt = CFString::new("AXTrustedCheckOptionPrompt");
    let options = CFDictionary::from_CFType_pairs(&[(prompt, CFBoolean::true_value())]);
    // SAFETY: the documented Accessibility bridge borrows the managed Core Foundation dictionary.
    unsafe {
        AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef());
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
        }
    }
}

/// An entry that only switches a built-in on or off, or filters its tools. It defines no server.
pub(crate) fn is_builtin_switch(server: &serde_json::Value) -> bool {
    server.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|key| matches!(key.as_str(), "enabled" | "tools"))
    })
}

/// A command or URL under the same name replaces the built-in; the Settings switch saves only
/// `{"enabled": …}`, which keeps the built-in and its current driver path. A switch for a
/// built-in this Hull does not have is left out.
pub(crate) fn with_builtin_mcp_servers(
    mut servers: BTreeMap<String, serde_json::Value>,
) -> BTreeMap<String, serde_json::Value> {
    let name = "computer-use";
    let saved = servers.remove(name);
    servers.retain(|_, server| !is_builtin_switch(server));
    if let Some(server) = &saved
        && (server.get("command").is_some() || server.get("url").is_some())
    {
        servers.insert(name.to_owned(), server.clone());
    } else if let Some(driver) = desktop_helper()
        && let Some(home) = std::env::home_dir()
    {
        let enabled = saved.and_then(|server| server.get("enabled").cloned());
        servers.insert(
            name.to_owned(),
            serde_json::json!({
                "command": driver,
                "cwd": home,
                "enabled": enabled.unwrap_or(true.into()),
            }),
        );
    }
    servers
}

fn default_enabled() -> bool {
    true
}

/// An unset `${VAR}` saves: the server list then says which variable to set.
pub(crate) fn validate_host_mcp_import(name: &str, value: &serde_json::Value) -> bool {
    let Some(mut server) = value.as_object().cloned() else {
        return false;
    };
    server.insert("enabled".into(), true.into());
    matches!(
        parse_host_mcp_server(name, &serde_json::Value::Object(server), &[]),
        Ok(Some(_)) | Err(HostMcpConfigError::Unset(_))
    )
}

pub(crate) fn load_host_mcp_servers(
    servers: BTreeMap<String, serde_json::Value>,
    variables: &Variables,
) -> (Vec<McpServerRegistration>, Vec<McpServerFailure>) {
    let mut registrations = Vec::new();
    let mut failures = Vec::new();
    for (name, value) in servers {
        match parse_host_mcp_server(&name, &value, variables) {
            Ok(Some(registration)) => registrations.push(registration),
            Ok(None) => {}
            Err(error) => failures.push(McpServerFailure {
                server: name,
                reason: error.reason(),
            }),
        }
    }
    (registrations, failures)
}

/// One `mcp.json` entry ready to connect, or `None` when it is switched off.
pub(crate) fn parse_host_mcp_server(
    name: &str,
    value: &serde_json::Value,
    variables: &Variables,
) -> Result<Option<McpServerRegistration>, HostMcpConfigError> {
    let server = serde_json::from_value::<ProjectMcpServer>(value.clone())
        .map_err(|_| HostMcpConfigError::Invalid)?;
    if !server.enabled {
        return Ok(None);
    }
    if name.trim().is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let bytes = serde_json::to_vec(value).map_err(HostMcpConfigError::InvalidJson)?;
    let revision = ContentHash::sha256(&bytes);
    let registration = match transport(value) {
        HostMcpTransport::Stdio => {
            let cwd = server
                .cwd
                .as_deref()
                .map(PathBuf::from)
                .or_else(std::env::home_dir)
                .ok_or(HostMcpConfigError::Invalid)?;
            if !cwd.is_absolute() || !cwd.is_dir() {
                return Err(HostMcpConfigError::Invalid);
            }
            parse_stdio_server(&cwd, name, &server, revision, variables)?
        }
        HostMcpTransport::Http if server.cwd.is_none() => {
            parse_http_server(name, &server, revision, variables)?
        }
        HostMcpTransport::Http => return Err(HostMcpConfigError::Invalid),
        HostMcpTransport::Unknown if value["type"] == "sse" => {
            return Err(HostMcpConfigError::Unsupported(
                "Hull does not support the deprecated SSE transport. Use the server’s HTTP URL with type \"http\".",
            ));
        }
        HostMcpTransport::Unknown => {
            return Err(HostMcpConfigError::Unsupported(
                "Hull connects to MCP servers over stdio or HTTP only.",
            ));
        }
    };
    Ok(Some(registration.with_tools(server.tools)))
}

fn parse_stdio_server(
    project_root: &Path,
    name: &str,
    server: &ProjectMcpServer,
    revision: ContentHash,
    variables: &Variables,
) -> Result<McpServerRegistration, HostMcpConfigError> {
    let expand = |value: &str| expand_mcp_value(value, variables);
    if server.url.is_some() || !server.headers.is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let command = server
        .command
        .as_deref()
        .ok_or(HostMcpConfigError::Invalid)
        .and_then(expand)?;
    if command.trim().is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let arguments = server
        .args
        .iter()
        .map(|value| expand(value).map(OsString::from))
        .collect::<Result<Vec<_>, _>>()?;
    let environment = server
        .env
        .iter()
        .map(|(key, value)| {
            if key.is_empty() || key.contains('=') || key.contains('\0') {
                return Err(HostMcpConfigError::Invalid);
            }
            expand(value).map(|value| (OsString::from(key), OsString::from(value)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let config = StdioServer {
        program: command.into(),
        arguments,
        working_directory: project_root.to_path_buf(),
        environment,
    };
    Ok(McpServerRegistration::host_stdio(name, revision, config))
}

fn parse_http_server(
    name: &str,
    server: &ProjectMcpServer,
    revision: ContentHash,
    variables: &Variables,
) -> Result<McpServerRegistration, HostMcpConfigError> {
    let expand = |value: &str| expand_mcp_value(value, variables);
    if server.command.is_some() || !server.args.is_empty() || !server.env.is_empty() {
        return Err(HostMcpConfigError::Invalid);
    }
    let endpoint = server
        .url
        .as_deref()
        .ok_or(HostMcpConfigError::Invalid)
        .and_then(expand)?;
    if !crate::host_config::valid_endpoint(&endpoint) {
        return Err(HostMcpConfigError::Invalid);
    }
    let headers = server
        .headers
        .iter()
        .map(|(name, value)| expand(value).map(|value| (name.clone(), value)))
        .collect::<Result<Vec<_>, _>>()?;
    let headers = HttpHeaders::new(headers).map_err(|_| HostMcpConfigError::Invalid)?;
    Ok(McpServerRegistration::host_http(
        name, revision, endpoint, headers,
    ))
}

/// `${VAR}` and `${VAR:-default}`, as in Claude Code's `.mcp.json`.
fn expand_mcp_value(value: &str, variables: &Variables) -> Result<String, HostMcpConfigError> {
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
        let set = variables
            .iter()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.to_str());
        expanded.push_str(
            set.or(default)
                .ok_or_else(|| HostMcpConfigError::Unset(name.to_owned()))?,
        );
        remaining = tail;
    }
    expanded.push_str(remaining);
    Ok(expanded)
}

#[cfg(test)]
mod tests;

pub(crate) fn valid_server_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !name.chars().any(|ch| ch.is_control() || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}
