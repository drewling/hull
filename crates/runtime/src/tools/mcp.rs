use std::{collections::HashSet, sync::Arc};

use hull_core::{ContentHash, ProjectId};
use hull_mcp::{HttpHeaders, McpError, McpSession, McpToolCatalog, SessionKey, StdioServer};
use tokio_util::sync::CancellationToken;

/// Transport configuration for one Runtime-owned MCP session.
///
/// HTTP header values and stdio environment values are deliberately not formatted or logged.
pub enum McpTransportConfig {
    Stdio(StdioServer),
    StreamableHttp {
        endpoint: String,
        headers: HttpHeaders,
    },
}

/// Project-scoped MCP server configuration consumed by `Runtime::open_with_mcp_servers`.
///
/// The Runtime owns the resulting session and never returns its handle to the caller.
pub struct McpServerRegistration {
    pub(crate) key: SessionKey,
    pub(crate) transport: McpTransportConfig,
}

impl McpServerRegistration {
    /// Register an app-wide stdio server.
    #[must_use]
    pub fn host_stdio(server: &str, revision: ContentHash, config: StdioServer) -> Self {
        Self {
            key: SessionKey::host(server, revision),
            transport: McpTransportConfig::Stdio(config),
        }
    }

    /// Register an app-wide Streamable HTTP server.
    #[must_use]
    pub fn host_http(
        server: &str,
        revision: ContentHash,
        endpoint: String,
        headers: HttpHeaders,
    ) -> Self {
        Self {
            key: SessionKey::host(server, revision),
            transport: McpTransportConfig::StreamableHttp { endpoint, headers },
        }
    }

    /// Register a stdio server declared as `server` by the config at `config_revision`.
    #[must_use]
    pub fn stdio(
        project: ProjectId,
        server: &str,
        config_revision: ContentHash,
        config: StdioServer,
    ) -> Self {
        Self {
            key: SessionKey::new(project, server, config_revision),
            transport: McpTransportConfig::Stdio(config),
        }
    }

    /// Register a Streamable HTTP server declared as `server` by the config at `config_revision`.
    #[must_use]
    pub fn streamable_http(
        project: ProjectId,
        server: &str,
        config_revision: ContentHash,
        endpoint: String,
        headers: HttpHeaders,
    ) -> Self {
        Self {
            key: SessionKey::new(project, server, config_revision),
            transport: McpTransportConfig::StreamableHttp { endpoint, headers },
        }
    }
}

/// A configured server that could not be used. Reasons never include credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerFailure {
    pub server: String,
    pub reason: String,
}

/// Safe server metadata observed during the last successful project-context registration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectMcpStartupSnapshot {
    /// Configured server entries observed during registration.
    pub servers: Vec<ProjectMcpStartupServer>,
}

/// One configured server and the outcome observed during project-context registration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectMcpStartupServer {
    /// The server name, or `None` when the config key is empty or whitespace.
    pub name: Option<String>,
    /// A supported transport, or `None` when the config value does not identify one.
    pub transport: Option<ProjectMcpTransportKind>,
    /// The registration outcome observed at project open.
    pub outcome: ProjectMcpStartupOutcome,
}

/// A supported transport kind without endpoint or process configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectMcpTransportKind {
    /// A local stdio server.
    Stdio,
    /// A Streamable HTTP server.
    StreamableHttp,
}

/// The outcome observed for one server during project-context registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectMcpStartupOutcome {
    /// The server connected, exposed a valid catalog, and its tools were registered.
    Registered,
    /// The server was omitted because config, startup, discovery, or registration failed.
    Skipped,
    /// No registration outcome was observed for this entry.
    Unknown,
}

/// A connected server and the tools it listed.
pub(crate) struct ConnectedMcpServer {
    pub(crate) session: Arc<McpSession>,
    pub(crate) catalog: McpToolCatalog,
}

pub(crate) async fn connect_mcp_servers(
    registrations: Vec<McpServerRegistration>,
    shell_environment: Option<&crate::ShellEnvironment>,
    cancellation: CancellationToken,
) -> (
    Vec<ConnectedMcpServer>,
    Vec<(Option<hull_core::ProjectId>, McpServerFailure)>,
) {
    let mut seen = HashSet::new();
    let mut connected = Vec::new();
    let mut failures = Vec::new();
    for registration in registrations {
        let server = registration.key.server().to_owned();
        let project = registration.key.project();
        let result = if seen.insert(registration.key.clone()) {
            connect_one(registration, shell_environment, cancellation.clone()).await
        } else {
            Err(McpError::Connection("duplicate MCP server".into()))
        };
        match result {
            Ok(entry) => connected.push(entry),
            Err(_) => failures.push((
                project,
                McpServerFailure {
                    server,
                    reason: "MCP server could not connect or list tools.".into(),
                },
            )),
        }
    }
    (connected, failures)
}

async fn connect_one(
    registration: McpServerRegistration,
    shell_environment: Option<&crate::ShellEnvironment>,
    cancellation: CancellationToken,
) -> Result<ConnectedMcpServer, McpError> {
    let session = match registration.transport {
        McpTransportConfig::Stdio(server) => {
            McpSession::connect_stdio(
                registration.key,
                server,
                shell_environment
                    .ok_or_else(|| {
                        McpError::Connection("login shell environment unavailable".into())
                    })?
                    .values
                    .clone(),
                cancellation,
            )
            .await?
        }
        McpTransportConfig::StreamableHttp { endpoint, headers } => {
            McpSession::connect_http(registration.key, endpoint, headers, cancellation).await?
        }
    };
    let session = Arc::new(session);
    let error = match session.discover_tools().await {
        Ok(catalog)
            if catalog.tools.iter().all(|schema| {
                !schema.name.trim().is_empty() && schema.version > 0 && schema.schema.is_object()
            }) =>
        {
            return Ok(ConnectedMcpServer { session, catalog });
        }
        Ok(_) => McpError::Discovery("MCP server exposed an invalid tool schema".into()),
        Err(error) => error,
    };
    close_logged(std::slice::from_ref(&session)).await;
    Err(error)
}

/// Close sessions during cleanup, where the caller already has a more important error.
pub(crate) async fn close_logged(sessions: &[Arc<McpSession>]) {
    if let Err(error) = crate::close_mcp_sessions(sessions).await {
        tracing::warn!(%error, "closing MCP sessions failed");
    }
}
