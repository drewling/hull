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

/// One server that failed to connect or list its tools.
#[derive(Debug, thiserror::Error)]
#[error("MCP server {server:?} failed: {cause}")]
pub(crate) struct McpSetupError {
    server: String,
    cause: McpError,
}

/// A connected server and the tools it listed.
pub(crate) struct ConnectedMcpServer {
    pub(crate) session: Arc<McpSession>,
    pub(crate) catalog: McpToolCatalog,
}

/// Connect every registration and list its tools. On the first failure the servers already
/// connected are closed and the failing server is named.
pub(crate) async fn connect_mcp_servers(
    registrations: Vec<McpServerRegistration>,
) -> Result<Vec<ConnectedMcpServer>, McpSetupError> {
    let mut seen = HashSet::new();
    let mut connected: Vec<ConnectedMcpServer> = Vec::with_capacity(registrations.len());
    for registration in registrations {
        let server = registration.key.server().to_owned();
        let result = if seen.insert(registration.key.clone()) {
            connect_one(registration).await
        } else {
            Err(McpError::Connection("duplicate MCP server".into()))
        };
        match result {
            Ok(entry) => connected.push(entry),
            Err(cause) => {
                let sessions: Vec<_> = connected
                    .iter()
                    .map(|entry| entry.session.clone())
                    .collect();
                close_logged(&sessions).await;
                let error = McpSetupError { server, cause };
                tracing::warn!(%error, "MCP setup failed");
                return Err(error);
            }
        }
    }
    Ok(connected)
}

async fn connect_one(registration: McpServerRegistration) -> Result<ConnectedMcpServer, McpError> {
    let session = match registration.transport {
        McpTransportConfig::Stdio(server) => {
            McpSession::connect_stdio(
                registration.key,
                server,
                crate::project_shell_environment(std::env::vars_os()),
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
        Ok(catalog) => Ok(ConnectedMcpServer { session, catalog }),
        Err(error) => {
            close_logged(std::slice::from_ref(&session)).await;
            Err(error)
        }
    }
}

/// Close sessions during cleanup, where the caller already has a more important error.
pub(crate) async fn close_logged(sessions: &[Arc<McpSession>]) {
    if let Err(error) = crate::close_mcp_sessions(sessions).await {
        tracing::warn!(%error, "closing MCP sessions failed");
    }
}
