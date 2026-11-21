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

/// Project-scoped MCP server configuration consumed by `Runtime::new_with_mcp_servers`.
///
/// The Runtime owns the resulting session and never returns its handle to the caller.
pub struct McpServerRegistration {
    pub(crate) key: SessionKey,
    pub(crate) transport: McpTransportConfig,
}

impl McpServerRegistration {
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

struct McpConnectionFailure {
    error: McpError,
    cleanup_unconfirmed: bool,
}

impl From<McpError> for McpConnectionFailure {
    fn from(error: McpError) -> Self {
        Self {
            error,
            cleanup_unconfirmed: false,
        }
    }
}

pub(crate) async fn connect_mcp_servers(
    registrations: Vec<McpServerRegistration>,
    shell_environment: Option<&crate::ShellEnvironment>,
) -> (
    Vec<ConnectedMcpServer>,
    Vec<(hull_core::ProjectId, McpServerFailure)>,
) {
    let mut seen = HashSet::new();
    let mut connected = Vec::new();
    let mut failures = Vec::new();
    for registration in registrations {
        let server = registration.key.server().to_owned();
        let project = registration.key.project();
        let result = if seen.insert(registration.key.clone()) {
            connect_one(registration, shell_environment).await
        } else {
            Err(McpConnectionFailure::from(McpError::Connection(
                "duplicate MCP server".into(),
            )))
        };
        match result {
            Ok(entry) => connected.push(entry),
            Err(cause) => {
                let reason = if cause.cleanup_unconfirmed {
                    "MCP server discovery failed and candidate cleanup could not be confirmed"
                        .to_owned()
                } else {
                    cause.error.to_string()
                };
                failures.push((project, McpServerFailure { server, reason }));
            }
        }
    }
    (connected, failures)
}

async fn connect_one(
    registration: McpServerRegistration,
    shell_environment: Option<&crate::ShellEnvironment>,
) -> Result<ConnectedMcpServer, McpConnectionFailure> {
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
                CancellationToken::new(),
            )
            .await?
        }
        McpTransportConfig::StreamableHttp { endpoint, headers } => {
            McpSession::connect_http(
                registration.key,
                endpoint,
                headers,
                CancellationToken::new(),
            )
            .await?
        }
    };
    let session = Arc::new(session);
    match session.discover_tools().await {
        Ok(catalog)
            if catalog.tools.iter().all(|schema| {
                !schema.name.trim().is_empty() && schema.version > 0 && schema.schema.is_object()
            }) =>
        {
            Ok(ConnectedMcpServer { session, catalog })
        }
        Ok(_) => Err(close_after_discovery_failure(
            &session,
            McpError::Discovery("MCP server exposed an invalid tool schema".into()),
        )
        .await),
        Err(error) => Err(close_after_discovery_failure(&session, error).await),
    }
}

async fn close_after_discovery_failure(
    session: &Arc<McpSession>,
    error: McpError,
) -> McpConnectionFailure {
    let cleanup_unconfirmed = crate::close_mcp_sessions(std::slice::from_ref(session))
        .await
        .is_err();
    McpConnectionFailure {
        error,
        cleanup_unconfirmed,
    }
}

/// Close sessions during cleanup, where the caller already has a more important error.
pub(crate) async fn close_logged(sessions: &[Arc<McpSession>]) {
    if let Err(error) = crate::close_mcp_sessions(sessions).await {
        tracing::warn!(%error, "closing MCP sessions failed");
    }
}
