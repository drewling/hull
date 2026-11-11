use super::{RuntimeTool, ToolFuture, ToolInvocation, ToolRegistration, ToolScope};
use crate::{Runtime, RuntimeError};
use hull_core::{ContentHash, McpCall, ProjectId, Timestamp, ToolOutcome, ToolSchema};
use hull_mcp::{HttpHeaders, McpError, McpSession, McpToolCatalog, SessionKey, StdioServer};
use std::{collections::HashSet, sync::Arc};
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

/// A connected server and the tools it listed.
pub(crate) struct ConnectedMcpServer {
    pub(crate) session: Arc<McpSession>,
    pub(crate) catalog: McpToolCatalog,
}

pub(crate) async fn connect_mcp_servers(
    registrations: Vec<McpServerRegistration>,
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
            connect_one(registration).await
        } else {
            Err(McpError::Connection("duplicate MCP server".into()))
        };
        match result {
            Ok(entry) => connected.push(entry),
            Err(cause) => failures.push((
                project,
                McpServerFailure {
                    server,
                    reason: cause.to_string(),
                },
            )),
        }
    }
    (connected, failures)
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
        Ok(catalog)
            if catalog.tools.iter().all(|schema| {
                !schema.name.trim().is_empty() && schema.version > 0 && schema.schema.is_object()
            }) =>
        {
            Ok(ConnectedMcpServer { session, catalog })
        }
        Ok(_) => {
            close_logged(std::slice::from_ref(&session)).await;
            Err(McpError::Discovery(
                "MCP server exposed an invalid tool schema".into(),
            ))
        }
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

pub(super) struct Mcp {
    pub(super) schema: ToolSchema,
    pub(super) project: ProjectId,
    pub(super) session: Arc<McpSession>,
    pub(super) catalog_revision: ContentHash,
}

impl RuntimeTool for Mcp {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }
    fn scope(&self) -> ToolScope {
        ToolScope::Project(self.project)
    }
    fn execute<'a>(&'a self, runtime: &'a Runtime, invocation: ToolInvocation) -> ToolFuture<'a> {
        Box::pin(async move {
            let ToolInvocation {
                context: tool_execution_context,
                call,
                cancellation,
                ..
            } = invocation;
            let context = &tool_execution_context.run;
            let attempt = tool_execution_context.attempt;
            let Self {
                session,
                catalog_revision,
                ..
            } = self;
            Ok({
                let activity_registry = runtime.inner.tool_activity.clone();
                let activity_run = context.run;
                let activity_call = call.id();
                let request = McpCall::new(
                    context.clone(),
                    call.clone(),
                    catalog_revision.clone(),
                    self.schema().schema_hash.clone(),
                    Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(30)),
                );
                invoke_mcp_tool(&request, session, cancellation, move || {
                    activity_registry.begin(activity_run, attempt, activity_call)
                })
                .await?
            })
        })
    }
}

async fn invoke_mcp_tool(
    request: &McpCall,
    session: &McpSession,
    cancellation: CancellationToken,
    dispatch_started: impl FnOnce() -> Option<crate::tool_activity::ToolActivityGuard> + Send,
) -> Result<ToolOutcome, RuntimeError> {
    match session
        .invoke_with_dispatch_hook(request, &cancellation, dispatch_started)
        .await
    {
        Ok(result) => Ok(result.outcome().clone()),
        Err(McpError::CancelledBeforeDispatch | McpError::Closed) => Ok(ToolOutcome::Cancelled),
        Err(McpError::CallFailed(_)) if cancellation.is_cancelled() => Ok(ToolOutcome::Cancelled),
        Err(McpError::CallFailed(_)) => Ok(ToolOutcome::Error {
            code: "mcp_call_failed".into(),
            message:
                "MCP call may have been sent; check state before retrying. It is not replayed."
                    .into(),
        }),
        Err(_) => Err(RuntimeError::McpCallRejected),
    }
}

impl ToolRegistration {
    pub(crate) fn mcp(
        project: ProjectId,
        session: Arc<McpSession>,
        catalog_revision: ContentHash,
        schema: ToolSchema,
    ) -> Self {
        let mut registration = Self::new(Arc::new(Mcp {
            schema,
            project,
            session,
            catalog_revision,
        }));
        registration.is_mcp = true;
        registration
    }
}
